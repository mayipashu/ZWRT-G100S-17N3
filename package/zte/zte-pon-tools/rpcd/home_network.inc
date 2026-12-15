/* SPDX-License-Identifier: GPL-2.0-only */
static bool rpc_netdev_is_up(const char *ifname)
{
	char path[128];
	char buf[32];

	if (!ifname || ifname[0] == '\0')
		return false;
	if (snprintf(path, sizeof(path), "/sys/class/net/%.32s/operstate", ifname) >= (int)sizeof(path))
		return false;
	if (rpc_read_line(path, buf, sizeof(buf))) {
		if (strcmp(buf, "up") == 0)
			return true;
		if (strcmp(buf, "down") == 0 ||
		    strcmp(buf, "lowerlayerdown") == 0 ||
		    strcmp(buf, "notpresent") == 0)
			return false;
	}
	if (snprintf(path, sizeof(path), "/sys/class/net/%.32s/carrier", ifname) < (int)sizeof(path) &&
	    rpc_read_i32(path, -1) == 1)
		return true;
	if (snprintf(path, sizeof(path), "/sys/class/net/%.32s/flags", ifname) < (int)sizeof(path) &&
	    rpc_read_line(path, buf, sizeof(buf))) {
		unsigned long fl = strtoul(buf, NULL, 0);

		/* IFF_UP (0x1) | IFF_RUNNING (0x40) */
		return (fl & 0x41UL) == 0x41UL;
	}
	return false;
}

static void rpc_read_wifi(struct rpc_wifi_info *wifi)
{
	char state[24];

	memset(wifi, 0, sizeof(*wifi));

	if (rpc_read_file_raw("/sys/kernel/debug/zx279133_wifi",
			      g_home_scratch, sizeof(g_home_scratch)) > 0) {
		char *nl = strchr(g_home_scratch, '\n');
		char *p = g_home_scratch;

		if (nl)
			*nl = '\0';
		while (*p != '\0') {
			char *tok;

			while (*p != '\0' && isspace((unsigned char)*p))
				p++;
			if (*p == '\0')
				break;
			tok = p;
			while (*p != '\0' && !isspace((unsigned char)*p))
				p++;
			if (*p != '\0')
				*p++ = '\0';

			if (strncmp(tok, "woe_enabled=", 12) == 0) {
				wifi->woe_enabled = (tok[12] == '1');
			} else if (strncmp(tok, "mode=", 5) == 0) {
				rpc_copy_str(wifi->mode, sizeof(wifi->mode), tok + 5);
			} else if (strncmp(tok, "stas=", 5) == 0) {
				wifi->stas = (uint32_t)strtoul(tok + 5, NULL, 10);
			}
		}
	}

	if (rpc_read_line("/sys/class/net/phy0.1-ap0/operstate", state, sizeof(state)))
		wifi->ap5_up = (strcmp(state, "up") == 0);
	if (rpc_read_line("/sys/class/net/phy0.0-ap0/operstate", state, sizeof(state)))
		wifi->ap24_up = (strcmp(state, "up") == 0);
}

static bool rpc_read_autorate_rtt(double *out_rtt_ms)
{
	struct stat sb;
	time_t now_wall;
	char buf[512];
	char *p;
	bool seen_running = false;
	bool running = true;
	bool got_rtt = false;
	double rtt = 0.0;

	if (stat("/var/run/sqm-npu-autorate.state", &sb) != 0)
		return false;
	now_wall = time(NULL);
	if (now_wall == (time_t)-1)
		return false;
	if (now_wall > sb.st_mtime + 30 || sb.st_mtime > now_wall + 5)
		return false;
	if (rpc_read_file_raw("/var/run/sqm-npu-autorate.state", buf, sizeof(buf)) <= 0)
		return false;

	p = buf;
	while (*p != '\0') {
		char *tok;
		char *eq;

		while (*p != '\0' && isspace((unsigned char)*p))
			p++;
		if (*p == '\0')
			break;
		tok = p;
		while (*p != '\0' && !isspace((unsigned char)*p))
			p++;
		if (*p != '\0')
			*p++ = '\0';
		eq = strchr(tok, '=');
		if (!eq)
			continue;
		*eq++ = '\0';
		if (strcmp(tok, "running") == 0) {
			seen_running = true;
			running = (atoi(eq) != 0);
		} else if (strcmp(tok, "rtt_ms") == 0) {
			char *endp = NULL;
			double v;

			errno = 0;
			v = strtod(eq, &endp);
			if (errno == 0 && endp != eq && *endp == '\0' &&
			    v > 0.0 && v < 60000.0) {
				rtt = v;
				got_rtt = true;
			}
		}
	}

	if ((seen_running && !running) || !got_rtt)
		return false;
	*out_rtt_ms = (double)((uint64_t)(rtt * 10.0 + 0.5)) / 10.0;
	return true;
}

static void rpc_read_wan(const struct zte_pon_shm *snap, bool has_shm,
			 uint64_t now_ms, struct rpc_wan_info *wan)
{
	int best_rank = -1;
	char *p;

	memset(wan, 0, sizeof(*wan));

	if (rpc_read_file_raw("/proc/net/dev", g_home_scratch, sizeof(g_home_scratch)) > 0) {
		p = g_home_scratch;
		while (*p != '\0') {
			char *eol = strchr(p, '\n');
			char *line = p;
			char *colon;
			char *name;
			size_t nlen;
			int rank = -1;
			bool up = false;
			unsigned long long rx_b = 0ULL, tx_b = 0ULL;

			if (eol) {
				*eol = '\0';
				p = eol + 1;
			} else {
				p += strlen(p);
			}
			colon = strchr(line, ':');
			if (!colon)
				continue;
			*colon = '\0';
			name = line;
			while (*name != '\0' && isspace((unsigned char)*name))
				name++;
			nlen = strlen(name);
			while (nlen > 0U && isspace((unsigned char)name[nlen - 1U]))
				name[--nlen] = '\0';
			if (nlen == 0U)
				continue;

			if (strcmp(name, "pppoe-wan") == 0) {
				up = rpc_netdev_is_up(name);
				rank = 4;
			} else if (strncmp(name, "pon.", 4) == 0 && name[4] != '\0') {
				up = rpc_netdev_is_up(name);
				rank = up ? 3 : 2;
			} else if (strcmp(name, "pon") == 0) {
				up = rpc_netdev_is_up(name);
				rank = 1;
			} else if (strcmp(name, "eth0") == 0) {
				up = rpc_netdev_is_up(name);
				rank = 0;
			} else {
				continue;
			}

			if (rank <= best_rank)
				continue;
			if (sscanf(colon + 1,
				   "%llu %*u %*u %*u %*u %*u %*u %*u %llu",
				   &rx_b, &tx_b) != 2)
				continue;

			best_rank = rank;
			rpc_copy_str(wan->ifname, sizeof(wan->ifname), name);
			wan->up = up;
			wan->rx_bytes = (uint64_t)rx_b;
			wan->tx_bytes = (uint64_t)tx_b;
			if (best_rank == 4)
				break;
		}
	}

	if (wan->ifname[0] != '\0') {
		if (g_wan_prev.valid && strcmp(g_wan_prev.ifname, wan->ifname) == 0) {
			if (now_ms >= g_wan_prev.ts_ms && (now_ms - g_wan_prev.ts_ms) >= 200ULL) {
				uint64_t dt_ms = now_ms - g_wan_prev.ts_ms;
				uint64_t drx = (wan->rx_bytes >= g_wan_prev.rx_bytes) ?
					       (wan->rx_bytes - g_wan_prev.rx_bytes) : 0ULL;
				uint64_t dtx = (wan->tx_bytes >= g_wan_prev.tx_bytes) ?
					       (wan->tx_bytes - g_wan_prev.tx_bytes) : 0ULL;

				wan->rx_bps = (drx <= UINT64_MAX / 8000ULL) ?
					      (drx * 8000ULL) / dt_ms : (drx / dt_ms) * 8000ULL;
				wan->tx_bps = (dtx <= UINT64_MAX / 8000ULL) ?
					      (dtx * 8000ULL) / dt_ms : (dtx / dt_ms) * 8000ULL;
				g_wan_prev.rx_bytes = wan->rx_bytes;
				g_wan_prev.tx_bytes = wan->tx_bytes;
				g_wan_prev.ts_ms = now_ms;
				g_wan_prev.rx_bps = wan->rx_bps;
				g_wan_prev.tx_bps = wan->tx_bps;
			} else {
				wan->rx_bps = g_wan_prev.rx_bps;
				wan->tx_bps = g_wan_prev.tx_bps;
			}
		} else {
			if (has_shm && snap->ports[0].present &&
			    strcmp(wan->ifname, snap->ports[0].name) == 0) {
				wan->rx_bps = snap->ports[0].rx_bps;
				wan->tx_bps = snap->ports[0].tx_bps;
			}
			rpc_copy_str(g_wan_prev.ifname, sizeof(g_wan_prev.ifname), wan->ifname);
			g_wan_prev.rx_bytes = wan->rx_bytes;
			g_wan_prev.tx_bytes = wan->tx_bytes;
			g_wan_prev.ts_ms = now_ms;
			g_wan_prev.rx_bps = wan->rx_bps;
			g_wan_prev.tx_bps = wan->tx_bps;
			g_wan_prev.valid = true;
		}
	}

	wan->has_rtt = rpc_read_autorate_rtt(&wan->rtt_ms);
}
