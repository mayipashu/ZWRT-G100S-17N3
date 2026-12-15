/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * In-process native rpcd C plugin (/usr/lib/rpcd/zte-pon.so) for LuCI v4.
 * Reads /var/run/zte-pon.shm directly inside rpcd via C11 SeqLock mmap:
 *   - 0 fork/exec subprocesses per poll
 *   - < 0.20 ms ubus RPC response time
 *   - Delta static_gen protocol (~480 B steady tick vs ~16 KB full dump)
 *   - Atomic viewer heartbeat waking zte-pond 2s sampling on demand
 *
 * Compiled by the package Makefile with -std=c11 and no feature-test macro, so
 * clock_gettime()/CLOCK_MONOTONIC would stay hidden behind musl's
 * __POSIX_VISIBLE guard. Declare _GNU_SOURCE before the first system header.
 */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif

#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/utsname.h>
#include <time.h>
#include <unistd.h>

#include <rpcd/plugin.h>

#include "zte_pon_shm.h"

enum {
	RPC_TICK_GEN,
	__RPC_TICK_MAX,
};

static const struct blobmsg_policy rpc_tick_policy[__RPC_TICK_MAX] = {
	[RPC_TICK_GEN] = { .name = "gen", .type = BLOBMSG_TYPE_INT32 },
};

static struct blob_buf g_rbuf;
static int g_shm_fd = -1;
static volatile struct zte_pon_shm *g_shm_map = NULL;
static ino_t g_shm_ino = 0;

static uint64_t rpc_mono_ms(void)
{
	struct timespec ts;

	if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0)
		return 0;
	return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000L);
}

static volatile struct zte_pon_shm *rpc_ensure_shm(void)
{
	struct stat sb;
	void *m;
	int fd;

	if (g_shm_map) {
		if (stat(ZTE_PON_SHM_PATH, &sb) == 0 && sb.st_ino == g_shm_ino &&
		    (size_t)sb.st_size >= sizeof(struct zte_pon_shm))
			return g_shm_map;
		munmap((void *)g_shm_map, sizeof(struct zte_pon_shm));
		g_shm_map = NULL;
		if (g_shm_fd >= 0) {
			close(g_shm_fd);
			g_shm_fd = -1;
		}
	}

	fd = open(ZTE_PON_SHM_PATH, O_RDWR | O_CLOEXEC);
	if (fd < 0)
		fd = open(ZTE_PON_SHM_PATH, O_RDONLY | O_CLOEXEC);
	if (fd < 0)
		return NULL;
	if (fstat(fd, &sb) != 0 || (size_t)sb.st_size < sizeof(struct zte_pon_shm)) {
		close(fd);
		return NULL;
	}
	m = mmap(NULL, sizeof(struct zte_pon_shm), PROT_READ | PROT_WRITE,
		 MAP_SHARED, fd, 0);
	if (m == MAP_FAILED)
		m = mmap(NULL, sizeof(struct zte_pon_shm), PROT_READ,
			 MAP_SHARED, fd, 0);
	if (m == MAP_FAILED) {
		close(fd);
		return NULL;
	}
	g_shm_fd = fd;
	g_shm_ino = sb.st_ino;
	g_shm_map = (volatile struct zte_pon_shm *)m;
	return g_shm_map;
}

static void rpc_add_null(struct blob_buf *b, const char *name)
{
	blobmsg_add_field(b, BLOBMSG_TYPE_UNSPEC, name, NULL, 0);
}

static void rpc_link_flag(const char *name, bool valid, bool up)
{
	if (valid)
		blobmsg_add_u8(&g_rbuf, name, up);
	else
		rpc_add_null(&g_rbuf, name);
}

static const char *rpc_vlan_act_str(uint8_t act)
{
	switch (act) {
	case 1:
		return "translate";
	case 2:
		return "push_ani";
	default:
		return "pass";
	}
}

static int rpc_emit_shm_payload(struct ubus_context *ctx,
				struct ubus_request_data *req,
				uint32_t client_gen, bool force_full)
{
	volatile struct zte_pon_shm *shm = rpc_ensure_shm();
	struct zte_pon_shm snap;
	uint64_t t0_ns = 0, t1_ns = 0;
	struct timespec ts0, ts1;
	bool full;
	void *tbl, *sub, *arr;

	if (clock_gettime(CLOCK_MONOTONIC, &ts0) == 0)
		t0_ns = (uint64_t)ts0.tv_sec * 1000000000ULL + (uint64_t)ts0.tv_nsec;

	blob_buf_init(&g_rbuf, 0);

	/* Reject abandoned snapshots after a crash. Allow two idle periods. */
	if (!shm || !zte_pon_shm_read_snapshot(shm, &snap) ||
	    !snap.mono_ms || rpc_mono_ms() > snap.mono_ms + 60000ULL) {
		blobmsg_add_u8(&g_rbuf, "ok", 0);
		blobmsg_add_string(&g_rbuf, "error", "shm_unavailable");
		return ubus_send_reply(ctx, req, g_rbuf.head);
	}

	/* Touch atomic viewer lease so zte-pond runs 2s live sampling while UI is open */
	if (fcntl(g_shm_fd, F_GETFL) & O_RDWR)
		__atomic_store_n(&shm->last_viewer_ms, rpc_mono_ms(), __ATOMIC_RELAXED);

	full = force_full || client_gen == 0U || client_gen != snap.static_gen;

	blobmsg_add_u8(&g_rbuf, "ok", 1);
	blobmsg_add_u8(&g_rbuf, "delta", !full);
	blobmsg_add_string(&g_rbuf, "engine", "shm-seqlock-v4");
	blobmsg_add_u32(&g_rbuf, "static_gen", snap.static_gen);
	blobmsg_add_u32(&g_rbuf, "seq", snap.seq);
	blobmsg_add_u64(&g_rbuf, "mono_ms", snap.mono_ms);
	blobmsg_add_u32(&g_rbuf, "sample_interval_ms", snap.sample_interval_ms);

	/* 1. Driver live status */
	tbl = blobmsg_open_table(&g_rbuf, "driver");
	blobmsg_add_u8(&g_rbuf, "present", snap.drv_present != 0U);
	if (snap.epon_fec_flags & ZTE_EPON_FEC_VALID) {
		blobmsg_add_u8(&g_rbuf, "fec_rx_en", !!(snap.epon_fec_flags & ZTE_EPON_FEC_RX));
		blobmsg_add_u8(&g_rbuf, "fec_tx_en", !!(snap.epon_fec_flags & ZTE_EPON_FEC_TX));
	}
	blobmsg_add_string(&g_rbuf, "mode", snap.mode_str);
	blobmsg_add_u32(&g_rbuf, "mode_id", snap.pon_mode_id);
	blobmsg_add_string(&g_rbuf, "onu_state", snap.onu_state_str);
	blobmsg_add_u32(&g_rbuf, "onu_state_num", snap.onu_state_num);
	blobmsg_add_string(&g_rbuf, "tx_enabled", snap.tx_enabled ? "1" : "0");
	blobmsg_add_string(&g_rbuf, "rx_los", snap.rx_los ? "1" : "0");
	blobmsg_add_string(&g_rbuf, "bosa_opsd", snap.bosa_opsd ? "1" : "0");
	blobmsg_add_string(&g_rbuf, "pll_locked", snap.pll_locked ? "1" : "0");
	blobmsg_add_string(&g_rbuf, "cdr_locked", snap.cdr_locked ? "1" : "0");
	blobmsg_add_string(&g_rbuf, "ds_synced", snap.ds_synced ? "1" : "0");
	blobmsg_add_string(&g_rbuf, "keys_derived", snap.keys_derived ? "1" : "0");
	blobmsg_add_string(&g_rbuf, "omci_mic_verified", snap.omci_mic_verified ? "1" : "0");
	blobmsg_add_string(&g_rbuf, "service_ready", snap.service_ready ? "1" : "0");
	if (snap.loid_auth_status != 0xffU) {
		char abuf[8];
		snprintf(abuf, sizeof(abuf), "%u", (unsigned int)snap.loid_auth_status);
		blobmsg_add_string(&g_rbuf, "loid_auth_status", abuf);
	} else {
		blobmsg_add_string(&g_rbuf, "loid_auth_status", "");
	}
	blobmsg_add_string(&g_rbuf, "onu_id", snap.onu_id_str);
	blobmsg_add_u32(&g_rbuf, "eqd", snap.eqd);
	blobmsg_add_u32(&g_rbuf, "ploam_rx_cnt", snap.ploam_rx_cnt);
	blobmsg_add_u32(&g_rbuf, "ploam_tx_cnt", snap.ploam_tx_cnt);
	blobmsg_add_u32(&g_rbuf, "omci_rx_cnt", snap.omci_rx_cnt);
	blobmsg_add_u32(&g_rbuf, "omci_tx_cnt", snap.omci_tx_cnt);
	blobmsg_add_u32(&g_rbuf, "o5_stall_recoveries", snap.o5_stall_recoveries);
	blobmsg_add_u32(&g_rbuf, "deactivate_cnt", snap.deactivate_cnt);
	if (full) {
		blobmsg_add_string(&g_rbuf, "sn", snap.active_sn);
		blobmsg_add_string(&g_rbuf, "loid", snap.active_loid);
		blobmsg_add_string(&g_rbuf, "pon_tag", snap.pon_tag_hex);
		blobmsg_add_string(&g_rbuf, "serdes_sequence", snap.serdes_seq);
		blobmsg_add_u32(&g_rbuf, "omci_tx_mode", snap.omci_tx_mode);
		blobmsg_add_u32(&g_rbuf, "omci_ik_mode", snap.omci_ik_mode);
	}
	blobmsg_close_table(&g_rbuf, tbl);

	/* 2. zte-pond control plane */
	tbl = blobmsg_open_table(&g_rbuf, "pond");
	blobmsg_add_string(&g_rbuf, "version", snap.pond_version);
	blobmsg_add_string(&g_rbuf, "protocol", snap.pond_protocol);
	blobmsg_add_string(&g_rbuf, "pon_netdev", snap.pon_netdev);
	blobmsg_add_string(&g_rbuf, "backend_state", snap.pond_state);
	blobmsg_add_u8(&g_rbuf, "loid_configured", snap.pond_loid_cfg != 0U);
	if (snap.pond_auth_status >= 0)
		blobmsg_add_u32(&g_rbuf, "authentication_status", (uint32_t)snap.pond_auth_status);
	else
		rpc_add_null(&g_rbuf, "authentication_status");
	blobmsg_add_string(&g_rbuf, "authentication_meaning", snap.pond_auth_meaning);
	blobmsg_add_string(&g_rbuf, "olt_vendor_id", snap.olt_vendor_id);
	if (snap.active_alloc_id)
		blobmsg_add_u32(&g_rbuf, "active_alloc_id", snap.active_alloc_id);
	else
		rpc_add_null(&g_rbuf, "active_alloc_id");
	if (snap.active_gem_id)
		blobmsg_add_u32(&g_rbuf, "active_gem_id", snap.active_gem_id);
	else
		rpc_add_null(&g_rbuf, "active_gem_id");
	blobmsg_add_u32(&g_rbuf, "mib_count", snap.mib_count);
	blobmsg_add_u32(&g_rbuf, "tcont_count", snap.tcont_count);
	blobmsg_add_u32(&g_rbuf, "gem_port_count", snap.gem_port_count);
	blobmsg_add_u32(&g_rbuf, "vlan_rule_count", snap.vlan_rule_count);
	blobmsg_add_u64(&g_rbuf, "parse_errors", snap.pond_parse_errs);
	arr = blobmsg_open_array(&g_rbuf, "vlan_ids");
	for (uint8_t k = 0; k < snap.vlan_id_cnt && k < 16U; k++)
		blobmsg_add_u32(&g_rbuf, NULL, snap.vlan_ids[k]);
	blobmsg_close_array(&g_rbuf, arr);
	blobmsg_close_table(&g_rbuf, tbl);

	/* 3. Upstream Optical DDM + 60-point circular sparkline */
	tbl = blobmsg_open_table(&g_rbuf, "optical");
	blobmsg_add_string(&g_rbuf, "i2c_bus", snap.opt_i2c_bus);
	blobmsg_add_string(&g_rbuf, "chip", snap.opt_chip);
	blobmsg_add_string(&g_rbuf, "calib_partition", snap.opt_calib_part);
	blobmsg_add_string(&g_rbuf, "calib_status", snap.opt_calib_status);
	blobmsg_add_u32(&g_rbuf, "calib_bytes", snap.opt_calib_bytes);
	blobmsg_add_u8(&g_rbuf, "calib_busy", snap.opt_calib_busy != 0U);
	if (snap.opt_valid_ddm) {
		blobmsg_add_double(&g_rbuf, "temp_c", (double)snap.opt_temp_x100 / 100.0);
		blobmsg_add_double(&g_rbuf, "vcc_v", (double)snap.opt_vcc_mv / 1000.0);
		blobmsg_add_double(&g_rbuf, "tx_bias_ma", (double)snap.opt_bias_ua10 / 100.0);
		blobmsg_add_double(&g_rbuf, "tx_power_dbm", (double)snap.opt_tx_dbm_x100 / 100.0);
		blobmsg_add_double(&g_rbuf, "rx_power_dbm", (double)snap.opt_rx_dbm_x100 / 100.0);
	} else {
		rpc_add_null(&g_rbuf, "temp_c");
		rpc_add_null(&g_rbuf, "vcc_v");
		rpc_add_null(&g_rbuf, "tx_bias_ma");
		rpc_add_null(&g_rbuf, "tx_power_dbm");
		rpc_add_null(&g_rbuf, "rx_power_dbm");
	}
	if (full && snap.opt_ring_count > 0U) {
		uint16_t cnt = snap.opt_ring_count > ZTE_PON_SHM_HIST_LEN ?
			       ZTE_PON_SHM_HIST_LEN : snap.opt_ring_count;
		uint16_t start = (uint16_t)((snap.opt_ring_head + ZTE_PON_SHM_HIST_LEN - cnt) %
					    ZTE_PON_SHM_HIST_LEN);

		arr = blobmsg_open_array(&g_rbuf, "rx_history_dbm");
		for (uint16_t k = 0; k < cnt; k++) {
			uint16_t pos = (uint16_t)((start + k) % ZTE_PON_SHM_HIST_LEN);
			int16_t rv = snap.rx_dbm_ring[pos];

			if (rv != ZTE_PON_SHM_DBM_INVALID)
				blobmsg_add_double(&g_rbuf, NULL, (double)rv / 100.0);
		}
		blobmsg_close_array(&g_rbuf, arr);
	}
	blobmsg_close_table(&g_rbuf, tbl);

	/* 4. NPU Offload + System Telemetry + 6-Port Matrix with live rx_bps/tx_bps */
	tbl = blobmsg_open_table(&g_rbuf, "npu");
	sub = blobmsg_open_table(&g_rbuf, "offload");
	blobmsg_add_u8(&g_rbuf, "flow_offloading", snap.npu_flow_offload != 0U);
	blobmsg_add_u8(&g_rbuf, "flow_offloading_hw", snap.npu_flow_offload_hw != 0U);
	blobmsg_add_u32(&g_rbuf, "fullcone", snap.npu_fullcone);
	blobmsg_add_u8(&g_rbuf, "ready", snap.npu_ready != 0U);
	blobmsg_add_u32(&g_rbuf, "api", snap.npu_api);
	blobmsg_add_u32(&g_rbuf, "ddr_mb", snap.npu_ddr_mb);
	blobmsg_add_u32(&g_rbuf, "seddr_mb", snap.npu_seddr_mb);
	blobmsg_add_u32(&g_rbuf, "zcam_used", snap.npu_zcam_used);
	if (snap.npu_conntrack_total != UINT32_MAX)
		blobmsg_add_u32(&g_rbuf, "conntrack_total", snap.npu_conntrack_total);
	if (snap.npu_conntrack_offload != UINT32_MAX)
		blobmsg_add_u32(&g_rbuf, "conntrack_offload", snap.npu_conntrack_offload);
	blobmsg_add_u8(&g_rbuf, "qos_enabled", snap.npu_qos_enabled != 0U);
	blobmsg_add_u8(&g_rbuf, "l2br_armed", snap.npu_l2br_armed != 0U);
	blobmsg_add_string(&g_rbuf, "tcp_cc", snap.npu_tcp_cc);
	blobmsg_add_string(&g_rbuf, "wan_ports", snap.npu_wan_ports);
	const uint16_t links = snap.npu_zx201_flags;
	const struct zte_pon_shm_port *lan1 = &snap.ports[ZTE_ZX201_LAN1_INDEX];

	rpc_link_flag("zx279201_ready", links & ZTE_ZX201_READY_VALID, snap.npu_zx201_ready);
	blobmsg_add_string(&g_rbuf, "zx279201_chip_id", snap.npu_zx201_id);
	rpc_link_flag("zx279201_10g_link", links & ZTE_ZX201_CPU_VALID, snap.npu_zx201_10g_link);
	rpc_link_flag("zx279201_2500basex_link", links & ZTE_ZX201_XMAC3_VALID, links & ZTE_ZX201_XMAC3_UP);
	rpc_link_flag("zx279201_phy_link", links & ZTE_ZX201_PHY_VALID, snap.npu_zx201_phy_link);
	if ((links & ZTE_ZX201_SPI_LINKS) && lan1->speed_mbps > 0)
		blobmsg_add_u32(&g_rbuf, "zx279201_speed_mbps", (uint32_t)lan1->speed_mbps);
	else
		rpc_add_null(&g_rbuf, "zx279201_speed_mbps");
	if ((links & ZTE_ZX201_SPI_LINKS) && lan1->duplex[0])
		blobmsg_add_string(&g_rbuf, "zx279201_duplex", lan1->duplex);
	else
		rpc_add_null(&g_rbuf, "zx279201_duplex");
	blobmsg_close_table(&g_rbuf, sub);

	sub = blobmsg_open_table(&g_rbuf, "system");
	blobmsg_add_u32(&g_rbuf, "cpu_cur_khz", snap.sys_cpu_cur_khz);
	blobmsg_add_u32(&g_rbuf, "cpu_max_khz", snap.sys_cpu_max_khz);
	blobmsg_add_string(&g_rbuf, "cpu_gov", snap.sys_cpu_gov);
	if (snap.sys_temp_cpu_x10 > -1000)
		blobmsg_add_double(&g_rbuf, "temp_cpu_c", (double)snap.sys_temp_cpu_x10 / 10.0);
	else
		rpc_add_null(&g_rbuf, "temp_cpu_c");
	if (snap.sys_temp_wifi24_x10 > -1000)
		blobmsg_add_double(&g_rbuf, "temp_wifi24_c", (double)snap.sys_temp_wifi24_x10 / 10.0);
	else
		rpc_add_null(&g_rbuf, "temp_wifi24_c");
	if (snap.sys_temp_wifi5_x10 > -1000)
		blobmsg_add_double(&g_rbuf, "temp_wifi5_c", (double)snap.sys_temp_wifi5_x10 / 10.0);
	else
		rpc_add_null(&g_rbuf, "temp_wifi5_c");
	blobmsg_add_u32(&g_rbuf, "mem_total_kb", snap.sys_mem_total_kb);
	blobmsg_add_u32(&g_rbuf, "mem_used_kb", snap.sys_mem_used_kb);
	blobmsg_add_u32(&g_rbuf, "mem_avail_kb", snap.sys_mem_avail_kb);
	blobmsg_add_u32(&g_rbuf, "zram_total_kb", snap.sys_zram_total_kb);
	blobmsg_add_u32(&g_rbuf, "zram_used_kb", snap.sys_zram_used_kb);
	blobmsg_add_string(&g_rbuf, "load1", snap.sys_load1);
	blobmsg_add_u32(&g_rbuf, "uptime_sec", snap.sys_uptime_sec);
	blobmsg_close_table(&g_rbuf, sub);

	arr = blobmsg_open_array(&g_rbuf, "ports");
	for (uint8_t k = 0; k < snap.port_count && k < ZTE_PON_SHM_MAX_PORTS; k++) {
		const struct zte_pon_shm_port *pt = &snap.ports[k];

		if (!pt->present)
			continue;
		sub = blobmsg_open_table(&g_rbuf, NULL);
		blobmsg_add_string(&g_rbuf, "name", pt->name);
		blobmsg_add_string(&g_rbuf, "cap", pt->cap);
		rpc_link_flag("up", k != ZTE_ZX201_LAN1_INDEX ||
			      !(links & ZTE_ZX201_SPI_LINKS) || (links & ZTE_ZX201_PHY_VALID), pt->up);
		blobmsg_add_u32(&g_rbuf, "speed", pt->speed_mbps > 0 ? (uint32_t)pt->speed_mbps : 0U);
		blobmsg_add_string(&g_rbuf, "duplex", pt->duplex);
		blobmsg_add_string(&g_rbuf, "operstate", pt->operstate);
		blobmsg_add_u64(&g_rbuf, "rx_bytes", pt->rx_bytes);
		blobmsg_add_u64(&g_rbuf, "tx_bytes", pt->tx_bytes);
		blobmsg_add_u64(&g_rbuf, "rx_bps", pt->rx_bps);
		blobmsg_add_u64(&g_rbuf, "tx_bps", pt->tx_bps);
		blobmsg_close_table(&g_rbuf, sub);
	}
	blobmsg_close_array(&g_rbuf, arr);
	blobmsg_close_table(&g_rbuf, tbl);

	/* 5. FTTR Downstream Mini-OLT */
	if (snap.fttr_present) {
		uint16_t flags = snap.fttr_flags;
		bool counts = (flags & ZTE_FTTR_COUNTS_VALID) && snap.fttr_onu_online <= snap.fttr_onu_total;
		char hex_buf[24];
		char chip_hex[16], die_hex[16], addr_hex[12];

		snprintf(chip_hex, sizeof(chip_hex), "0x%08x", snap.fttr_zx201_chip_id);
		snprintf(die_hex, sizeof(die_hex), "0x%08x", snap.fttr_die_temp_raw);
		snprintf(addr_hex, sizeof(addr_hex), "0x%02x", snap.fttr_bosa_addr);
		for (int b = 0; b < 10; b++)
			snprintf(hex_buf + b * 2, 3, "%02x", snap.fttr_raw_ddm[b]);

		tbl = blobmsg_open_table(&g_rbuf, "fttr");
		blobmsg_add_u8(&g_rbuf, "present", 1);
		blobmsg_add_string(&g_rbuf, "mode", snap.fttr_mode);
		blobmsg_add_string(&g_rbuf, "miniolt_phase", snap.fttr_phase);
		blobmsg_add_u8(&g_rbuf, "onu_counts_valid", counts);
		if (counts) {
			blobmsg_add_u32(&g_rbuf, "onu_online", snap.fttr_onu_online);
			blobmsg_add_u32(&g_rbuf, "onu_total", snap.fttr_onu_total);
		} else {
			rpc_add_null(&g_rbuf, "onu_online");
			rpc_add_null(&g_rbuf, "onu_total");
		}

		sub = blobmsg_open_table(&g_rbuf, "zx279201");
		rpc_link_flag("ready", flags & ZTE_FTTR_READY_VALID, snap.fttr_zx201_ready);
		rpc_link_flag("tx_disable", flags & ZTE_FTTR_TX_VALID, snap.fttr_tx_disable);
		rpc_link_flag("serdes_enabled", flags & ZTE_FTTR_SERDES_VALID, flags & ZTE_FTTR_ENABLED);
		rpc_link_flag("pll_locked", flags & ZTE_FTTR_SERDES_VALID, flags & ZTE_FTTR_PLL_LOCKED);
		rpc_link_flag("rx_los", flags & ZTE_FTTR_SERDES_VALID, flags & ZTE_FTTR_RX_LOS);
		rpc_link_flag("cdr_locked", flags & ZTE_FTTR_SERDES_VALID, flags & ZTE_FTTR_CDR_LOCKED);
		rpc_link_flag("urxr_init_done", flags & ZTE_FTTR_GPON_VALID, flags & ZTE_FTTR_URXR_DONE);
		rpc_link_flag("udbr_init_done", flags & ZTE_FTTR_GPON_VALID, flags & ZTE_FTTR_UDBR_DONE);
		if (snap.fttr_zx201_chip_id)
			blobmsg_add_string(&g_rbuf, "chip_id", chip_hex);
		else
			rpc_add_null(&g_rbuf, "chip_id");
		if (flags & ZTE_FTTR_READY_VALID) {
			blobmsg_add_u8(&g_rbuf, "pon_abs", snap.fttr_pon_abs != 0U);
			blobmsg_add_u8(&g_rbuf, "bob_reset_n", snap.fttr_bob_rst_n != 0U);
			blobmsg_add_u8(&g_rbuf, "fttr_ctrl_en", snap.fttr_ctrl_en != 0U);
			blobmsg_add_string(&g_rbuf, "die_temp_raw", die_hex);
		}
		blobmsg_close_table(&g_rbuf, sub);

		sub = blobmsg_open_table(&g_rbuf, "bosa");
		blobmsg_add_u8(&g_rbuf, "present", snap.fttr_bosa_present != 0U);
		blobmsg_add_u32(&g_rbuf, "i2c_bus", snap.fttr_bosa_bus);
		blobmsg_add_string(&g_rbuf, "i2c_addr", addr_hex);
		blobmsg_add_string(&g_rbuf, "chip", snap.fttr_bosa_present ? snap.fttr_bosa_chip : "");
		blobmsg_add_u8(&g_rbuf, "calibrated", snap.fttr_bosa_calibrated != 0U);
		blobmsg_add_string(&g_rbuf, "calib_partition", snap.fttr_calib_part);
		blobmsg_add_string(&g_rbuf, "raw_ddm_hex", snap.fttr_bosa_present ? hex_buf : "");
		blobmsg_add_u8(&g_rbuf, "valid_ddm", snap.fttr_bosa_valid_ddm != 0U);
		if (snap.fttr_bosa_valid_ddm) {
			blobmsg_add_double(&g_rbuf, "temp_c", (double)snap.fttr_temp_x100 / 100.0);
			blobmsg_add_double(&g_rbuf, "vcc_v", (double)snap.fttr_vcc_mv / 1000.0);
			blobmsg_add_double(&g_rbuf, "tx_bias_ma", (double)snap.fttr_bias_ua10 / 100.0);
			blobmsg_add_double(&g_rbuf, "tx_power_dbm", (double)snap.fttr_tx_dbm_x100 / 100.0);
			blobmsg_add_double(&g_rbuf, "rx_power_dbm", (double)snap.fttr_rx_dbm_x100 / 100.0);
		}
		blobmsg_close_table(&g_rbuf, sub);
		blobmsg_close_table(&g_rbuf, tbl);
	}

	/* 6. Static/Topology blocks (omitted on steady delta ticks when static_gen matches!) */
	if (full) {
		tbl = blobmsg_open_table(&g_rbuf, "factory");
		blobmsg_add_string(&g_rbuf, "param_partition", snap.fac_param_part);
		blobmsg_add_string(&g_rbuf, "model", snap.fac_model);
		blobmsg_add_string(&g_rbuf, "hw_ver", snap.fac_hw_ver);
		blobmsg_add_string(&g_rbuf, "sn", snap.fac_sn);
		blobmsg_add_string(&g_rbuf, "vendor_id", snap.fac_vendor_id);
		blobmsg_add_string(&g_rbuf, "vssn", snap.fac_vssn);
		blobmsg_add_string(&g_rbuf, "mac", snap.fac_mac);
		blobmsg_add_string(&g_rbuf, "loid", snap.fac_loid);
		blobmsg_add_u8(&g_rbuf, "has_loid_password", snap.fac_has_loid_pw != 0U);
		blobmsg_close_table(&g_rbuf, tbl);

		tbl = blobmsg_open_table(&g_rbuf, "netdevs");
		sub = blobmsg_open_table(&g_rbuf, "pon");
		blobmsg_add_string(&g_rbuf, "name", snap.pon_netdev);
		blobmsg_add_u8(&g_rbuf, "present", snap.ports[0].present != 0U);
		blobmsg_add_u32(&g_rbuf, "carrier", snap.ports[0].up ? 1U : 0U);
		blobmsg_add_string(&g_rbuf, "operstate", snap.ports[0].operstate);
		blobmsg_add_u64(&g_rbuf, "rx_bytes", snap.ports[0].rx_bytes);
		blobmsg_add_u64(&g_rbuf, "tx_bytes", snap.ports[0].tx_bytes);
		blobmsg_close_table(&g_rbuf, sub);

		arr = blobmsg_open_array(&g_rbuf, "vlans");
		for (uint8_t k = 0; k < snap.vlan_count && k < ZTE_PON_SHM_MAX_VLANS; k++) {
			const struct zte_pon_shm_vlan *v = &snap.vlans[k];

			sub = blobmsg_open_table(&g_rbuf, NULL);
			blobmsg_add_string(&g_rbuf, "name", v->name);
			blobmsg_add_u8(&g_rbuf, "present", v->present != 0U);
			blobmsg_add_u32(&g_rbuf, "carrier", v->carrier);
			blobmsg_add_string(&g_rbuf, "operstate", v->operstate);
			blobmsg_add_u64(&g_rbuf, "rx_packets", v->rx_packets);
			blobmsg_add_u64(&g_rbuf, "rx_bytes", v->rx_bytes);
			blobmsg_add_u64(&g_rbuf, "tx_packets", v->tx_packets);
			blobmsg_add_u64(&g_rbuf, "tx_bytes", v->tx_bytes);
			blobmsg_close_table(&g_rbuf, sub);
		}
		blobmsg_close_array(&g_rbuf, arr);
		blobmsg_close_table(&g_rbuf, tbl);

		tbl = blobmsg_open_table(&g_rbuf, "datapath");
		blobmsg_add_u8(&g_rbuf, "service_ready", snap.service_ready != 0U);
		blobmsg_add_u32(&g_rbuf, "count", snap.flow_count);
		arr = blobmsg_open_array(&g_rbuf, "candidates");
		for (uint8_t k = 0; k < snap.flow_count && k < ZTE_PON_SHM_MAX_FLOWS; k++) {
			const struct zte_pon_shm_flow *f = &snap.flows[k];

			sub = blobmsg_open_table(&g_rbuf, NULL);
			blobmsg_add_u32(&g_rbuf, "alloc_id", f->alloc_id);
			blobmsg_add_u32(&g_rbuf, "gem_id", f->gem_id);
			blobmsg_add_u32(&g_rbuf, "uni_vid", f->uni_vid);
			blobmsg_add_u32(&g_rbuf, "ani_vid", f->ani_vid);
			blobmsg_add_string(&g_rbuf, "vlan_act_str", rpc_vlan_act_str(f->vlan_act));
			blobmsg_add_u32(&g_rbuf, "pbit_mask", f->pbit_mask);
			blobmsg_add_u8(&g_rbuf, "multicast", f->multicast != 0U);
			blobmsg_add_u8(&g_rbuf, "aes_enable", f->aes_enable != 0U);
			blobmsg_close_table(&g_rbuf, sub);
		}
		blobmsg_close_array(&g_rbuf, arr);
		blobmsg_close_table(&g_rbuf, tbl);

		tbl = blobmsg_open_table(&g_rbuf, "l2br");
		blobmsg_add_u8(&g_rbuf, "supported", snap.l2br_supported != 0U);
		blobmsg_add_u8(&g_rbuf, "ppu_armed", snap.l2br_ppu_armed != 0U);
		blobmsg_add_u32(&g_rbuf, "fdb_hw_programmed", snap.l2br_fdb_hw);
		blobmsg_add_u32(&g_rbuf, "fdb_cache_used", snap.l2br_fdb_used);
		blobmsg_add_u32(&g_rbuf, "pon_sta_rx_pkts", snap.l2br_pon_rx_pkts);
		blobmsg_add_u32(&g_rbuf, "pon_sta_tx_pkts", snap.l2br_pon_tx_pkts);
		arr = blobmsg_open_array(&g_rbuf, "slots");
		for (uint8_t k = 0; k < snap.l2br_slot_count && k < ZTE_PON_SHM_MAX_L2BR; k++) {
			const struct zte_pon_shm_l2br_slot *s = &snap.l2br_slots[k];

			sub = blobmsg_open_table(&g_rbuf, NULL);
			blobmsg_add_string(&g_rbuf, "bridge", s->bridge);
			blobmsg_add_string(&g_rbuf, "pon_ifname", s->pon_ifname);
			blobmsg_add_string(&g_rbuf, "mcast_ifname", s->mcast_ifname);
			blobmsg_add_string(&g_rbuf, "lan_ports", s->lan_ports);
			blobmsg_add_u32(&g_rbuf, "uni_vid", s->uni_vid);
			blobmsg_add_u32(&g_rbuf, "wire_vid", s->wire_vid);
			blobmsg_add_u32(&g_rbuf, "gem_id", s->gem_id);
			blobmsg_add_u32(&g_rbuf, "usch_qid", s->usch_qid);
			blobmsg_add_u32(&g_rbuf, "fdb_hw_active", s->fdb_hw_active);
			blobmsg_add_u32(&g_rbuf, "fdb_learned", s->fdb_learned);
			blobmsg_add_u32(&g_rbuf, "rx_pkts", s->rx_pkts);
			blobmsg_add_u32(&g_rbuf, "tx_pkts", s->tx_pkts);
			blobmsg_close_table(&g_rbuf, sub);
		}
		blobmsg_close_array(&g_rbuf, arr);
		blobmsg_close_table(&g_rbuf, tbl);
	}

	if (clock_gettime(CLOCK_MONOTONIC, &ts1) == 0) {
		t1_ns = (uint64_t)ts1.tv_sec * 1000000000ULL + (uint64_t)ts1.tv_nsec;
		if (t1_ns >= t0_ns)
			blobmsg_add_u32(&g_rbuf, "rpc_us",
					(uint32_t)((t1_ns - t0_ns + 500ULL) / 1000ULL));
	}

	return ubus_send_reply(ctx, req, g_rbuf.head);
}

static int rpc_zte_pon_tick(struct ubus_context *ctx, struct ubus_object *obj,
			    struct ubus_request_data *req, const char *method,
			    struct blob_attr *msg)
{
	struct blob_attr *tb[__RPC_TICK_MAX];
	uint32_t client_gen = 0U;

	(void)obj;
	(void)method;
	blobmsg_parse(rpc_tick_policy, __RPC_TICK_MAX, tb,
		      blob_data(msg), blob_len(msg));
	if (tb[RPC_TICK_GEN])
		client_gen = blobmsg_get_u32(tb[RPC_TICK_GEN]);
	return rpc_emit_shm_payload(ctx, req, client_gen, false);
}

static int rpc_zte_pon_snapshot(struct ubus_context *ctx, struct ubus_object *obj,
				struct ubus_request_data *req, const char *method,
				struct blob_attr *msg)
{
	(void)obj;
	(void)method;
	(void)msg;
	return rpc_emit_shm_payload(ctx, req, 0U, true);
}

/* =========================================================================
 * ZWRT 2.0 Homepage unified zero-fork telemetry (ubus: zte.pon home)
 * Pure direct syscalls (open/read/stat/statvfs/uname/opendir) — < 1 ms.
 * ========================================================================= */

#define RPC_HOME_MAX_CLIENTS	64U
#define RPC_HOME_MAX_SEEN_MACS	128U
#define RPC_HOME_MAX_LEASES	128U
#define RPC_HOME_MAX_WIFI_MACS	128U
#define RPC_HOME_MAX_BR_PORTS	32U

/* Linux kernel ABI struct __fdb_entry (16 bytes) for /sys/class/net/br-lan/brforward */
struct rpc_br_fdb_entry {
	uint8_t  mac_addr[6];
	uint8_t  port_no;
	uint8_t  is_local;
	uint32_t ageing_timer_value;
	uint8_t  port_hi;
	uint8_t  pad0;
	uint16_t unused;
};

_Static_assert(sizeof(struct rpc_br_fdb_entry) == 16U,
	       "rpc_br_fdb_entry must match Linux 16-byte __fdb_entry");

struct rpc_cpu_ticks {
	uint64_t user;
	uint64_t nice;
	uint64_t system;
	uint64_t idle;
	uint64_t iowait;
	uint64_t irq;
	uint64_t softirq;
	uint64_t steal;
	bool     valid;
};

struct rpc_cpu_pct {
	uint32_t cpu0_pct;
	uint32_t cpu1_pct;
	uint32_t total_pct;
	uint32_t sirq_pct;
	uint32_t irq_pct;
	uint32_t usr_pct;
	uint32_t sys_pct;
};

struct rpc_mem_info {
	uint32_t total_kb;
	uint32_t avail_kb;
	uint32_t used_kb;
	uint32_t free_kb;
	uint32_t buffers_kb;
	uint32_t cached_kb;
	uint32_t slab_kb;
	uint32_t used_pct;
	uint32_t zram_total_kb;
	uint32_t zram_used_kb;
};

struct rpc_wifi_info {
	bool     woe_enabled;
	char     mode[32];
	uint32_t stas;
	bool     ap5_up;
	bool     ap24_up;
};

struct rpc_wan_info {
	char     ifname[32];
	bool     up;
	uint64_t rx_bytes;
	uint64_t tx_bytes;
	uint64_t rx_bps;
	uint64_t tx_bps;
	bool     has_rtt;
	double   rtt_ms;
};

struct rpc_usb_info {
	bool mounted;
	char device[32];
	char mountpoint[128];
};

struct rpc_dhcp_lease {
	uint8_t mac[6];
	char    ip[24];
	char    hostname[64];
};

struct rpc_client_entry {
	char ip[24];
	char mac[18];
	char hostname[64];
	bool wireless;
};

struct rpc_clients_info {
	uint32_t total;
	uint32_t wired;
	uint32_t wireless;
	uint32_t list_count;
	struct rpc_client_entry list[RPC_HOME_MAX_CLIENTS];
};

/* Single-threaded rpcd uloop buffers — keep stack frames tiny on musl */
static char g_home_scratch[16384];
static struct rpc_dhcp_lease g_home_leases[RPC_HOME_MAX_LEASES];
static struct rpc_clients_info g_home_clients;

static struct rpc_cpu_ticks g_cpu_prev_all;
static struct rpc_cpu_ticks g_cpu_prev_0;
static struct rpc_cpu_ticks g_cpu_prev_1;
static uint64_t g_cpu_prev_ms = 0ULL;
static struct rpc_cpu_pct g_cpu_last_pct;
static bool g_cpu_have_pct = false;

static struct {
	bool     valid;
	char     ifname[32];
	uint64_t rx_bytes;
	uint64_t tx_bytes;
	uint64_t ts_ms;
	uint64_t rx_bps;
	uint64_t tx_bps;
} g_wan_prev;

static void rpc_copy_str(char *dst, size_t dst_sz, const char *src)
{
	size_t n;

	if (!dst || dst_sz == 0U)
		return;
	if (!src) {
		dst[0] = '\0';
		return;
	}
	n = strlen(src);
	if (n >= dst_sz)
		n = dst_sz - 1U;
	memcpy(dst, src, n);
	dst[n] = '\0';
}

static bool rpc_contains_ci(const char *haystack, const char *needle)
{
	size_t nlen;

	if (!haystack || !needle)
		return false;
	nlen = strlen(needle);
	if (nlen == 0U)
		return true;
	for (const char *p = haystack; *p != '\0'; p++) {
		size_t i = 0U;

		while (i < nlen && p[i] != '\0' &&
		       tolower((unsigned char)p[i]) == tolower((unsigned char)needle[i]))
			i++;
		if (i == nlen)
			return true;
	}
	return false;
}

static ssize_t rpc_read_file_raw(const char *path, char *buf, size_t buf_sz)
{
	int fd;
	size_t total = 0U;

	if (!buf || buf_sz == 0U)
		return -1;
	buf[0] = '\0';

	fd = open(path, O_RDONLY | O_CLOEXEC);
	if (fd < 0)
		return -1;

	while (total + 1U < buf_sz) {
		ssize_t n = read(fd, buf + total, buf_sz - 1U - total);

		if (n > 0) {
			total += (size_t)n;
		} else if (n == 0) {
			break;
		} else {
			if (errno == EINTR)
				continue;
			close(fd);
			buf[0] = '\0';
			return -1;
		}
	}
	close(fd);
	buf[total] = '\0';
	return (ssize_t)total;
}

static bool rpc_read_line(const char *path, char *out, size_t out_sz)
{
	ssize_t n = rpc_read_file_raw(path, out, out_sz);
	size_t len;

	if (n <= 0) {
		if (out && out_sz > 0U)
			out[0] = '\0';
		return false;
	}
	len = (size_t)n;
	for (size_t i = 0U; i < len; i++) {
		if (out[i] == '\n' || out[i] == '\r') {
			out[i] = '\0';
			len = i;
			break;
		}
	}
	while (len > 0U && isspace((unsigned char)out[len - 1U]))
		out[--len] = '\0';
	return out[0] != '\0';
}

static uint64_t rpc_read_u64(const char *path, uint64_t defval)
{
	char buf[64];
	char *endp = NULL;
	unsigned long long v;

	if (!rpc_read_line(path, buf, sizeof(buf)))
		return defval;
	errno = 0;
	v = strtoull(buf, &endp, 10);
	if (errno != 0 || endp == buf)
		return defval;
	return (uint64_t)v;
}

static int32_t rpc_read_i32(const char *path, int32_t defval)
{
	char buf[64];
	char *endp = NULL;
	long v;

	if (!rpc_read_line(path, buf, sizeof(buf)))
		return defval;
	errno = 0;
	v = strtol(buf, &endp, 10);
	if (errno != 0 || endp == buf)
		return defval;
	return (int32_t)v;
}

static uint32_t rpc_pct_u64(uint64_t num, uint64_t den)
{
	uint64_t v;

	if (den == 0ULL)
		return 0U;
	v = (num * 100ULL + den / 2ULL) / den;
	return v > 100ULL ? 100U : (uint32_t)v;
}

static void rpc_read_compatible(char *compat, size_t compat_sz,
				char *model, size_t model_sz)
{
	char raw[128];
	ssize_t n;

	compat[0] = '\0';
	n = rpc_read_file_raw("/proc/device-tree/compatible", raw, sizeof(raw));
	if (n > 0 && raw[0] != '\0') {
		/* First NUL-terminated string in device-tree compatible property */
		size_t len = strlen(raw);

		while (len > 0U && isspace((unsigned char)raw[len - 1U]))
			raw[--len] = '\0';
		rpc_copy_str(compat, compat_sz, raw);
	}
	if (compat[0] == '\0')
		rpc_read_line("/tmp/sysinfo/board_name", compat, compat_sz);

	if (rpc_contains_ci(compat, "g100s-17n3"))
		rpc_copy_str(model, model_sz, "G100S-17N3");
	else if (rpc_contains_ci(compat, "g100p-17n3"))
		rpc_copy_str(model, model_sz, "G100P-17N3");
	else if (rpc_contains_ci(compat, "f7715tv3"))
		rpc_copy_str(model, model_sz, "F7715TV3");
	else
		rpc_copy_str(model, model_sz, compat);
}

static void rpc_read_os_desc(char *out, size_t out_sz)
{
	char buf[1024];
	char *p;

	rpc_copy_str(out, out_sz, "iStoreOS 25.12");
	if (rpc_read_file_raw("/etc/openwrt_release", buf, sizeof(buf)) <= 0)
		return;

	p = buf;
	while (*p != '\0') {
		char *eol = strchr(p, '\n');
		char *line = p;

		if (eol) {
			*eol = '\0';
			p = eol + 1;
		} else {
			p += strlen(p);
		}
		while (*line != '\0' && isspace((unsigned char)*line))
			line++;
		if (strncmp(line, "DISTRIB_DESCRIPTION=", 20) == 0) {
			char *val = line + 20;
			size_t len = strlen(val);

			while (len > 0U && isspace((unsigned char)val[len - 1U]))
				val[--len] = '\0';
			if (len >= 2U &&
			    ((val[0] == '\'' && val[len - 1U] == '\'') ||
			     (val[0] == '"' && val[len - 1U] == '"'))) {
				val[len - 1U] = '\0';
				val++;
			}
			if (val[0] != '\0')
				rpc_copy_str(out, out_sz, val);
			return;
		}
	}
}

static void rpc_read_overlay_kb(uint64_t *free_kb, uint64_t *total_kb)
{
	struct statvfs sv;
	uint64_t bsize;

	*free_kb = 0ULL;
	*total_kb = 0ULL;

	if (statvfs("/overlay", &sv) != 0 || sv.f_blocks == 0) {
		if (statvfs("/", &sv) != 0 || sv.f_blocks == 0)
			return;
	}
	bsize = sv.f_frsize ? (uint64_t)sv.f_frsize : (uint64_t)sv.f_bsize;
	if (bsize >= 1024ULL && (bsize % 1024ULL) == 0ULL) {
		uint64_t kpb = bsize / 1024ULL;

		*total_kb = (uint64_t)sv.f_blocks * kpb;
		*free_kb = (uint64_t)sv.f_bavail * kpb;
	} else {
		*total_kb = ((uint64_t)sv.f_blocks * bsize) / 1024ULL;
		*free_kb = ((uint64_t)sv.f_bavail * bsize) / 1024ULL;
	}
}

static bool rpc_parse_cpu_line(const char *s, struct rpc_cpu_ticks *t)
{
	unsigned long long u = 0, ni = 0, sy = 0, id = 0;
	unsigned long long io = 0, ir = 0, si = 0, st = 0;
	int n;

	memset(t, 0, sizeof(*t));
	n = sscanf(s, "%llu %llu %llu %llu %llu %llu %llu %llu",
		   &u, &ni, &sy, &id, &io, &ir, &si, &st);
	if (n < 4)
		return false;
	t->user = (uint64_t)u;
	t->nice = (uint64_t)ni;
	t->system = (uint64_t)sy;
	t->idle = (uint64_t)id;
	t->iowait = (uint64_t)io;
	t->irq = (uint64_t)ir;
	t->softirq = (uint64_t)si;
	t->steal = (uint64_t)st;
	t->valid = true;
	return true;
}

static uint32_t rpc_calc_busy_pct(const struct rpc_cpu_ticks *prev,
				  const struct rpc_cpu_ticks *cur)
{
	uint64_t d_usr, d_sys, d_idle, d_irq, d_sirq, d_tot;

	if (!prev->valid || !cur->valid)
		return 0U;
	d_usr = ((cur->user >= prev->user) ? (cur->user - prev->user) : 0ULL) +
		((cur->nice >= prev->nice) ? (cur->nice - prev->nice) : 0ULL);
	d_sys = ((cur->system >= prev->system) ? (cur->system - prev->system) : 0ULL) +
		((cur->steal >= prev->steal) ? (cur->steal - prev->steal) : 0ULL);
	d_idle = ((cur->idle >= prev->idle) ? (cur->idle - prev->idle) : 0ULL) +
		 ((cur->iowait >= prev->iowait) ? (cur->iowait - prev->iowait) : 0ULL);
	d_irq = (cur->irq >= prev->irq) ? (cur->irq - prev->irq) : 0ULL;
	d_sirq = (cur->softirq >= prev->softirq) ? (cur->softirq - prev->softirq) : 0ULL;
	d_tot = d_usr + d_sys + d_idle + d_irq + d_sirq;
	if (d_tot == 0ULL)
		return 0U;
	return rpc_pct_u64(d_tot - d_idle, d_tot);
}

static void rpc_sample_cpu_pct(uint64_t now_ms, struct rpc_cpu_pct *out)
{
	struct rpc_cpu_ticks cur_all, cur_0, cur_1;
	char *p;

	memset(out, 0, sizeof(*out));
	if (g_cpu_prev_all.valid && g_cpu_have_pct &&
	    now_ms >= g_cpu_prev_ms && (now_ms - g_cpu_prev_ms) < 250ULL) {
		*out = g_cpu_last_pct;
		return;
	}

	memset(&cur_all, 0, sizeof(cur_all));
	memset(&cur_0, 0, sizeof(cur_0));
	memset(&cur_1, 0, sizeof(cur_1));

	if (rpc_read_file_raw("/proc/stat", g_home_scratch, sizeof(g_home_scratch)) <= 0) {
		if (g_cpu_have_pct)
			*out = g_cpu_last_pct;
		return;
	}

	p = g_home_scratch;
	while (*p != '\0') {
		char *eol = strchr(p, '\n');
		char *line = p;

		if (eol) {
			*eol = '\0';
			p = eol + 1;
		} else {
			p += strlen(p);
		}
		if (strncmp(line, "cpu ", 4) == 0) {
			rpc_parse_cpu_line(line + 4, &cur_all);
		} else if (strncmp(line, "cpu0 ", 5) == 0) {
			rpc_parse_cpu_line(line + 5, &cur_0);
		} else if (strncmp(line, "cpu1 ", 5) == 0) {
			rpc_parse_cpu_line(line + 5, &cur_1);
		} else if (strncmp(line, "cpu", 3) != 0) {
			break;
		}
	}

	if (!cur_all.valid) {
		if (g_cpu_have_pct)
			*out = g_cpu_last_pct;
		return;
	}

	if (!g_cpu_prev_all.valid) {
		g_cpu_prev_all = cur_all;
		g_cpu_prev_0 = cur_0;
		g_cpu_prev_1 = cur_1;
		g_cpu_prev_ms = now_ms;
		return;
	}

	{
		uint64_t d_usr = ((cur_all.user >= g_cpu_prev_all.user) ?
				  (cur_all.user - g_cpu_prev_all.user) : 0ULL) +
				 ((cur_all.nice >= g_cpu_prev_all.nice) ?
				  (cur_all.nice - g_cpu_prev_all.nice) : 0ULL);
		uint64_t d_sys = ((cur_all.system >= g_cpu_prev_all.system) ?
				  (cur_all.system - g_cpu_prev_all.system) : 0ULL) +
				 ((cur_all.steal >= g_cpu_prev_all.steal) ?
				  (cur_all.steal - g_cpu_prev_all.steal) : 0ULL);
		uint64_t d_idle = ((cur_all.idle >= g_cpu_prev_all.idle) ?
				   (cur_all.idle - g_cpu_prev_all.idle) : 0ULL) +
				  ((cur_all.iowait >= g_cpu_prev_all.iowait) ?
				   (cur_all.iowait - g_cpu_prev_all.iowait) : 0ULL);
		uint64_t d_irq = (cur_all.irq >= g_cpu_prev_all.irq) ?
				 (cur_all.irq - g_cpu_prev_all.irq) : 0ULL;
		uint64_t d_sirq = (cur_all.softirq >= g_cpu_prev_all.softirq) ?
				  (cur_all.softirq - g_cpu_prev_all.softirq) : 0ULL;
		uint64_t d_tot = d_usr + d_sys + d_idle + d_irq + d_sirq;

		if (d_tot > 0ULL) {
			struct rpc_cpu_pct pct;

			pct.total_pct = rpc_pct_u64(d_tot - d_idle, d_tot);
			pct.usr_pct = rpc_pct_u64(d_usr, d_tot);
			pct.sys_pct = rpc_pct_u64(d_sys, d_tot);
			pct.irq_pct = rpc_pct_u64(d_irq, d_tot);
			pct.sirq_pct = rpc_pct_u64(d_sirq, d_tot);
			pct.cpu0_pct = rpc_calc_busy_pct(&g_cpu_prev_0, &cur_0);
			pct.cpu1_pct = rpc_calc_busy_pct(&g_cpu_prev_1, &cur_1);

			g_cpu_last_pct = pct;
			g_cpu_have_pct = true;
			g_cpu_prev_all = cur_all;
			g_cpu_prev_0 = cur_0;
			g_cpu_prev_1 = cur_1;
			g_cpu_prev_ms = now_ms;
		}
	}

	if (g_cpu_have_pct)
		*out = g_cpu_last_pct;
}

static void rpc_read_loadavg(const struct zte_pon_shm *snap, bool has_shm,
			     char load1[16], char load5[16], char load15[16])
{
	char buf[96];

	rpc_copy_str(load1, 16U, (has_shm && snap->sys_load1[0]) ? snap->sys_load1 : "0.00");
	rpc_copy_str(load5, 16U, "0.00");
	rpc_copy_str(load15, 16U, "0.00");

	if (rpc_read_line("/proc/loadavg", buf, sizeof(buf))) {
		char a[16], b[16], c[16];

		if (sscanf(buf, "%15s %15s %15s", a, b, c) == 3) {
			rpc_copy_str(load1, 16U, a);
			rpc_copy_str(load5, 16U, b);
			rpc_copy_str(load15, 16U, c);
		}
	}
}

static void rpc_read_memory(const struct zte_pon_shm *snap, bool has_shm,
			    struct rpc_mem_info *mem)
{
	bool got_avail = false;
	char *p;

	memset(mem, 0, sizeof(*mem));

	if (rpc_read_file_raw("/proc/meminfo", g_home_scratch, sizeof(g_home_scratch)) > 0) {
		p = g_home_scratch;
		while (*p != '\0') {
			char *eol = strchr(p, '\n');
			char *line = p;

			if (eol) {
				*eol = '\0';
				p = eol + 1;
			} else {
				p += strlen(p);
			}
			if (strncmp(line, "MemTotal:", 9) == 0) {
				mem->total_kb = (uint32_t)strtoul(line + 9, NULL, 10);
			} else if (strncmp(line, "MemFree:", 8) == 0) {
				mem->free_kb = (uint32_t)strtoul(line + 8, NULL, 10);
			} else if (strncmp(line, "MemAvailable:", 13) == 0) {
				mem->avail_kb = (uint32_t)strtoul(line + 13, NULL, 10);
				got_avail = true;
			} else if (strncmp(line, "Buffers:", 8) == 0) {
				mem->buffers_kb = (uint32_t)strtoul(line + 8, NULL, 10);
			} else if (strncmp(line, "Cached:", 7) == 0) {
				mem->cached_kb = (uint32_t)strtoul(line + 7, NULL, 10);
			} else if (strncmp(line, "Slab:", 5) == 0) {
				mem->slab_kb = (uint32_t)strtoul(line + 5, NULL, 10);
			}
		}
	}

	if (mem->total_kb == 0U && has_shm) {
		mem->total_kb = snap->sys_mem_total_kb;
		mem->avail_kb = snap->sys_mem_avail_kb;
		mem->used_kb = snap->sys_mem_used_kb;
	} else {
		if (!got_avail) {
			uint64_t est = (uint64_t)mem->free_kb +
				       (uint64_t)mem->buffers_kb +
				       (uint64_t)mem->cached_kb;
			mem->avail_kb = (est > (uint64_t)mem->total_kb) ?
					mem->total_kb : (uint32_t)est;
		}
		mem->used_kb = (mem->total_kb > mem->avail_kb) ?
			       (mem->total_kb - mem->avail_kb) : 0U;
	}
	mem->used_pct = rpc_pct_u64((uint64_t)mem->used_kb, (uint64_t)mem->total_kb);

	if (rpc_read_file_raw("/proc/swaps", g_home_scratch, sizeof(g_home_scratch)) > 0) {
		uint32_t ztot = 0U, zused = 0U;

		p = g_home_scratch;
		while (*p != '\0') {
			char *eol = strchr(p, '\n');
			char *line = p;
			char sdev[48], stype[24];
			unsigned int sz = 0U, su = 0U;

			if (eol) {
				*eol = '\0';
				p = eol + 1;
			} else {
				p += strlen(p);
			}
			if (strstr(line, "zram") != NULL &&
			    sscanf(line, "%47s %23s %u %u", sdev, stype, &sz, &su) == 4) {
				ztot += sz;
				zused += su;
			}
		}
		mem->zram_total_kb = ztot;
		mem->zram_used_kb = zused;
	} else if (has_shm) {
		mem->zram_total_kb = snap->sys_zram_total_kb;
		mem->zram_used_kb = snap->sys_zram_used_kb;
	}
}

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

static void rpc_unescape_mount_path(const char *src, char *dst, size_t dst_sz)
{
	size_t di = 0U;

	if (!dst || dst_sz == 0U)
		return;
	for (size_t si = 0U; src[si] != '\0' && di + 1U < dst_sz; si++) {
		if (src[si] == '\\' &&
		    src[si + 1U] >= '0' && src[si + 1U] <= '3' &&
		    src[si + 2U] >= '0' && src[si + 2U] <= '7' &&
		    src[si + 3U] >= '0' && src[si + 3U] <= '7') {
			unsigned int ch = (unsigned int)(src[si + 1U] - '0') * 64U +
					  (unsigned int)(src[si + 2U] - '0') * 8U +
					  (unsigned int)(src[si + 3U] - '0');
			dst[di++] = (char)ch;
			si += 3U;
		} else {
			dst[di++] = src[si];
		}
	}
	dst[di] = '\0';
}

static void rpc_read_usb_mount(struct rpc_usb_info *usb)
{
	char *p;
	int best_prio = -1;

	memset(usb, 0, sizeof(*usb));
	if (rpc_read_file_raw("/proc/mounts", g_home_scratch, sizeof(g_home_scratch)) <= 0)
		return;

	p = g_home_scratch;
	while (*p != '\0') {
		char *eol = strchr(p, '\n');
		char *line = p;
		char src[64], mp_raw[192];

		if (eol) {
			*eol = '\0';
			p = eol + 1;
		} else {
			p += strlen(p);
		}
		if (sscanf(line, "%63s %191s", src, mp_raw) != 2)
			continue;
		if (strncmp(src, "/dev/sd", 7) != 0 &&
		    strncmp(src, "/dev/nvme", 9) != 0)
			continue;
		{
			char mp[128];
			int prio = 0;

			rpc_unescape_mount_path(mp_raw, mp, sizeof(mp));
			if (strncmp(mp, "/mnt/", 5) == 0)
				prio = 2;
			else if (strcmp(mp, "/") != 0 && strcmp(mp, "/overlay") != 0)
				prio = 1;
			if (prio > best_prio) {
				best_prio = prio;
				usb->mounted = true;
				rpc_copy_str(usb->device, sizeof(usb->device), src + 5);
				rpc_copy_str(usb->mountpoint, sizeof(usb->mountpoint), mp);
			}
		}
	}
}

static bool rpc_parse_mac(const char *s, uint8_t mac[6])
{
	unsigned int b[6];
	int consumed = 0;

	if (!s)
		return false;
	if (sscanf(s, "%2x:%2x:%2x:%2x:%2x:%2x%n",
		   &b[0], &b[1], &b[2], &b[3], &b[4], &b[5], &consumed) != 6)
		return false;
	if (consumed != 17)
		return false;
	if (s[consumed] != '\0' && !isspace((unsigned char)s[consumed]))
		return false;
	if (s[2] != ':' || s[5] != ':' || s[8] != ':' || s[11] != ':' || s[14] != ':')
		return false;
	for (int i = 0; i < 6; i++) {
		if (!isxdigit((unsigned char)s[i * 3]) ||
		    !isxdigit((unsigned char)s[i * 3 + 1]))
			return false;
		mac[i] = (uint8_t)b[i];
	}
	return true;
}

static void rpc_format_mac(const uint8_t mac[6], char out[18])
{
	static const char hex[] = "0123456789abcdef";

	for (int i = 0; i < 6; i++) {
		out[i * 3] = hex[(mac[i] >> 4) & 0x0fU];
		out[i * 3 + 1] = hex[mac[i] & 0x0fU];
		if (i < 5)
			out[i * 3 + 2] = ':';
	}
	out[17] = '\0';
}

static bool rpc_mac_is_valid(const uint8_t mac[6])
{
	bool all_zero = true;
	bool all_ff = true;

	for (int i = 0; i < 6; i++) {
		if (mac[i] != 0x00U)
			all_zero = false;
		if (mac[i] != 0xffU)
			all_ff = false;
	}
	return !all_zero && !all_ff;
}

static bool rpc_mac_set_has(const uint8_t set[][6], size_t cnt, const uint8_t mac[6])
{
	for (size_t i = 0U; i < cnt; i++) {
		if (memcmp(set[i], mac, 6U) == 0)
			return true;
	}
	return false;
}

static void rpc_mac_set_add(uint8_t set[][6], size_t *cnt, size_t cap, const uint8_t mac[6])
{
	if (!rpc_mac_is_valid(mac) || *cnt >= cap)
		return;
	if (rpc_mac_set_has(set, *cnt, mac))
		return;
	memcpy(set[*cnt], mac, 6U);
	(*cnt)++;
}

static bool rpc_is_wireless_ifname(const char *ifname)
{
	char path[192];
	struct stat sb;

	if (!ifname || ifname[0] == '\0')
		return false;
	if (snprintf(path, sizeof(path), "/sys/class/net/%.63s/phy80211", ifname) < (int)sizeof(path) &&
	    stat(path, &sb) == 0)
		return true;
	if (snprintf(path, sizeof(path), "/sys/class/net/%.63s/wireless", ifname) < (int)sizeof(path) &&
	    stat(path, &sb) == 0)
		return true;
	return strncmp(ifname, "phy", 3) == 0 ||
	       strncmp(ifname, "wlan", 4) == 0 ||
	       strncmp(ifname, "wl", 2) == 0 ||
	       strncmp(ifname, "rax", 3) == 0 ||
	       strncmp(ifname, "ra", 2) == 0 ||
	       strncmp(ifname, "ath", 3) == 0;
}

static void rpc_collect_wifi_macs_brfdb(uint8_t wifi_macs[][6], size_t *cnt, size_t cap)
{
	uint16_t wifi_ports[RPC_HOME_MAX_BR_PORTS];
	size_t wifi_port_cnt = 0U;
	DIR *dir;
	struct dirent *ent;
	int fd;

	dir = opendir("/sys/class/net/br-lan/brif");
	if (!dir)
		return;

	while ((ent = readdir(dir)) != NULL && wifi_port_cnt < RPC_HOME_MAX_BR_PORTS) {
		char path[192];
		char buf[32];

		if (ent->d_name[0] == '.')
			continue;
		if (!rpc_is_wireless_ifname(ent->d_name))
			continue;
		if (snprintf(path, sizeof(path), "/sys/class/net/br-lan/brif/%.63s/port_no",
			     ent->d_name) >= (int)sizeof(path))
			continue;
		if (rpc_read_line(path, buf, sizeof(buf))) {
			unsigned long pno = strtoul(buf, NULL, 0);

			if (pno > 0UL && pno <= 0xffffUL)
				wifi_ports[wifi_port_cnt++] = (uint16_t)pno;
		}
	}
	closedir(dir);

	if (wifi_port_cnt == 0U)
		return;

	fd = open("/sys/class/net/br-lan/brforward", O_RDONLY | O_CLOEXEC);
	if (fd < 0)
		return;

	for (int chunks = 0; chunks < 8 && *cnt < cap; chunks++) {
		struct rpc_br_fdb_entry recs[64];
		ssize_t n = read(fd, recs, sizeof(recs));
		size_t count;

		if (n <= 0)
			break;
		count = (size_t)n / sizeof(struct rpc_br_fdb_entry);
		for (size_t i = 0U; i < count; i++) {
			uint16_t pno;

			if (recs[i].is_local)
				continue;
			pno = (uint16_t)(((uint16_t)recs[i].port_hi << 8) |
					 (uint16_t)recs[i].port_no);
			for (size_t j = 0U; j < wifi_port_cnt; j++) {
				if (wifi_ports[j] == pno) {
					rpc_mac_set_add(wifi_macs, cnt, cap, recs[i].mac_addr);
					break;
				}
			}
		}
		if (count < 64U)
			break;
	}
	close(fd);
}

static void rpc_collect_wifi_macs_debugfs(uint8_t wifi_macs[][6], size_t *cnt, size_t cap)
{
	DIR *root;
	struct dirent *phy_ent;
	int phy_scanned = 0;

	root = opendir("/sys/kernel/debug/ieee80211");
	if (!root)
		return;

	while ((phy_ent = readdir(root)) != NULL && phy_scanned < 8 && *cnt < cap) {
		char path[256];
		DIR *phy_dir;

		if (strncmp(phy_ent->d_name, "phy", 3) != 0)
			continue;
		phy_scanned++;

		/* MT7996 WOE per-STA offload table catches HW-offloaded STAs even if brfdb aged */
		if (snprintf(path, sizeof(path), "/sys/kernel/debug/ieee80211/%.32s/mt76/woe_tx",
			     phy_ent->d_name) < (int)sizeof(path) &&
		    rpc_read_file_raw(path, g_home_scratch, sizeof(g_home_scratch)) > 0) {
			char *p = g_home_scratch;

			while (*p != '\0' && *cnt < cap) {
				char *eol = strchr(p, '\n');
				char *line = p;
				uint8_t mac[6];

				if (eol) {
					*eol = '\0';
					p = eol + 1;
				} else {
					p += strlen(p);
				}
				while (*line != '\0' && isspace((unsigned char)*line))
					line++;
				if (rpc_parse_mac(line, mac))
					rpc_mac_set_add(wifi_macs, cnt, cap, mac);
			}
		}

		/* Standard mac80211 associated stations directories */
		if (snprintf(path, sizeof(path), "/sys/kernel/debug/ieee80211/%.32s",
			     phy_ent->d_name) >= (int)sizeof(path))
			continue;
		phy_dir = opendir(path);
		if (!phy_dir)
			continue;

		{
			struct dirent *nd_ent;

			while ((nd_ent = readdir(phy_dir)) != NULL && *cnt < cap) {
				char sta_path[320];
				DIR *sta_dir;
				struct dirent *sta_ent;

				if (strncmp(nd_ent->d_name, "netdev:", 7) != 0)
					continue;
				if (snprintf(sta_path, sizeof(sta_path),
					     "/sys/kernel/debug/ieee80211/%.32s/%.64s/stations",
					     phy_ent->d_name, nd_ent->d_name) >= (int)sizeof(sta_path))
					continue;
				sta_dir = opendir(sta_path);
				if (!sta_dir)
					continue;
				while ((sta_ent = readdir(sta_dir)) != NULL && *cnt < cap) {
					uint8_t mac[6];

					if (sta_ent->d_name[0] == '.')
						continue;
					if (rpc_parse_mac(sta_ent->d_name, mac))
						rpc_mac_set_add(wifi_macs, cnt, cap, mac);
				}
				closedir(sta_dir);
			}
		}
		closedir(phy_dir);
	}
	closedir(root);
}

static size_t rpc_read_dhcp_leases(struct rpc_dhcp_lease *leases, size_t max_leases)
{
	size_t cnt = 0U;
	char *p;

	if (rpc_read_file_raw("/tmp/dhcp.leases", g_home_scratch, sizeof(g_home_scratch)) <= 0)
		return 0U;

	p = g_home_scratch;
	while (*p != '\0') {
		char *eol = strchr(p, '\n');
		char *line = p;
		unsigned long long exp = 0ULL;
		char mac_s[24], ip_s[24], host_s[64];
		uint8_t mac[6];
		bool updated = false;

		if (eol) {
			*eol = '\0';
			p = eol + 1;
		} else {
			p += strlen(p);
		}
		if (sscanf(line, "%llu %23s %23s %63s", &exp, mac_s, ip_s, host_s) < 4)
			continue;
		if (!rpc_parse_mac(mac_s, mac) || !rpc_mac_is_valid(mac))
			continue;
		if (strcmp(host_s, "*") == 0 || strcmp(host_s, "-") == 0)
			host_s[0] = '\0';

		for (size_t i = 0U; i < cnt; i++) {
			if (memcmp(leases[i].mac, mac, 6U) == 0) {
				rpc_copy_str(leases[i].ip, sizeof(leases[i].ip), ip_s);
				if (host_s[0] != '\0')
					rpc_copy_str(leases[i].hostname, sizeof(leases[i].hostname), host_s);
				updated = true;
				break;
			}
		}
		if (!updated && cnt < max_leases) {
			memcpy(leases[cnt].mac, mac, 6U);
			rpc_copy_str(leases[cnt].ip, sizeof(leases[cnt].ip), ip_s);
			rpc_copy_str(leases[cnt].hostname, sizeof(leases[cnt].hostname), host_s);
			cnt++;
		}
	}
	return cnt;
}

static const char *rpc_find_lease_hostname(const struct rpc_dhcp_lease *leases,
					   size_t lease_cnt,
					   const uint8_t mac[6],
					   const char *ip)
{
	const char *fallback = "";

	for (size_t i = 0U; i < lease_cnt; i++) {
		if (memcmp(leases[i].mac, mac, 6U) != 0)
			continue;
		if (leases[i].hostname[0] == '\0')
			continue;
		if (ip && strcmp(leases[i].ip, ip) == 0)
			return leases[i].hostname;
		fallback = leases[i].hostname;
	}
	return fallback;
}

static void rpc_read_clients(struct rpc_clients_info *out)
{
	uint8_t wifi_macs[RPC_HOME_MAX_WIFI_MACS][6];
	size_t wifi_mac_cnt = 0U;
	uint8_t seen_macs[RPC_HOME_MAX_SEEN_MACS][6];
	size_t seen_cnt = 0U;
	size_t lease_cnt;
	char *p;
	bool first_line = true;

	memset(out, 0, sizeof(*out));

	rpc_collect_wifi_macs_brfdb(wifi_macs, &wifi_mac_cnt, RPC_HOME_MAX_WIFI_MACS);
	rpc_collect_wifi_macs_debugfs(wifi_macs, &wifi_mac_cnt, RPC_HOME_MAX_WIFI_MACS);
	lease_cnt = rpc_read_dhcp_leases(g_home_leases, RPC_HOME_MAX_LEASES);

	if (rpc_read_file_raw("/proc/net/arp", g_home_scratch, sizeof(g_home_scratch)) <= 0)
		return;

	p = g_home_scratch;
	while (*p != '\0') {
		char *eol = strchr(p, '\n');
		char *line = p;
		char ip_s[24], hw_s[16], flags_s[16], mac_s[24], mask_s[16], dev_s[32];
		uint8_t mac[6];
		unsigned long flags;
		bool is_wifi;

		if (eol) {
			*eol = '\0';
			p = eol + 1;
		} else {
			p += strlen(p);
		}
		if (first_line) {
			first_line = false;
			continue;
		}
		if (sscanf(line, "%23s %15s %15s %23s %15s %31s",
			   ip_s, hw_s, flags_s, mac_s, mask_s, dev_s) != 6)
			continue;
		if (strcmp(dev_s, "br-lan") != 0)
			continue;
		flags = strtoul(flags_s, NULL, 0);
		if (flags == 0UL)
			continue;
		if (!rpc_parse_mac(mac_s, mac) || !rpc_mac_is_valid(mac))
			continue;
		if (rpc_mac_set_has(seen_macs, seen_cnt, mac))
			continue;
		rpc_mac_set_add(seen_macs, &seen_cnt, RPC_HOME_MAX_SEEN_MACS, mac);

		is_wifi = rpc_mac_set_has(wifi_macs, wifi_mac_cnt, mac);
		out->total++;
		if (is_wifi)
			out->wireless++;
		else
			out->wired++;

		if (out->list_count < RPC_HOME_MAX_CLIENTS) {
			struct rpc_client_entry *ce = &out->list[out->list_count++];
			const char *hn = rpc_find_lease_hostname(g_home_leases, lease_cnt, mac, ip_s);

			rpc_copy_str(ce->ip, sizeof(ce->ip), ip_s);
			rpc_format_mac(mac, ce->mac);
			rpc_copy_str(ce->hostname, sizeof(ce->hostname), hn);
			ce->wireless = is_wifi;
		}
	}
}

static void rpc_emit_ports_fallback(void)
{
	static const char * const names[ZTE_PON_SHM_MAX_PORTS] = {
		"pon", "lan1", "lan2", "lan3", "lan4", "lan5"
	};
	static const char * const caps[ZTE_PON_SHM_MAX_PORTS] = {
		"10G/2.5G", "2.5G", "1G", "1G", "1G", "1G"
	};

	for (size_t i = 0U; i < ZTE_PON_SHM_MAX_PORTS; i++) {
		char path[128], duplex[16];
		struct stat sb;
		bool up;
		int32_t spd;
		uint64_t rxb, txb;
		void *sub;

		snprintf(path, sizeof(path), "/sys/class/net/%s", names[i]);
		if (stat(path, &sb) != 0)
			continue;

		snprintf(path, sizeof(path), "/sys/class/net/%s/carrier", names[i]);
		up = (rpc_read_i32(path, 0) == 1);

		snprintf(path, sizeof(path), "/sys/class/net/%s/speed", names[i]);
		spd = up ? rpc_read_i32(path, 0) : 0;
		if (spd < 0)
			spd = 0;

		snprintf(path, sizeof(path), "/sys/class/net/%s/duplex", names[i]);
		if (!rpc_read_line(path, duplex, sizeof(duplex)))
			rpc_copy_str(duplex, sizeof(duplex), "unknown");

		snprintf(path, sizeof(path), "/sys/class/net/%s/statistics/rx_bytes", names[i]);
		rxb = rpc_read_u64(path, 0ULL);
		snprintf(path, sizeof(path), "/sys/class/net/%s/statistics/tx_bytes", names[i]);
		txb = rpc_read_u64(path, 0ULL);

		sub = blobmsg_open_table(&g_rbuf, NULL);
		blobmsg_add_string(&g_rbuf, "name", names[i]);
		blobmsg_add_string(&g_rbuf, "cap", caps[i]);
		blobmsg_add_u8(&g_rbuf, "up", up ? 1 : 0);
		blobmsg_add_u32(&g_rbuf, "speed", (uint32_t)spd);
		blobmsg_add_string(&g_rbuf, "duplex", duplex);
		blobmsg_add_u64(&g_rbuf, "rx_bps", 0ULL);
		blobmsg_add_u64(&g_rbuf, "tx_bps", 0ULL);
		blobmsg_add_u64(&g_rbuf, "rx_bytes", rxb);
		blobmsg_add_u64(&g_rbuf, "tx_bytes", txb);
		blobmsg_close_table(&g_rbuf, sub);
	}
}

static int rpc_zte_pon_home(struct ubus_context *ctx, struct ubus_object *obj,
			    struct ubus_request_data *req, const char *method,
			    struct blob_attr *msg)
{
	volatile struct zte_pon_shm *shm = rpc_ensure_shm();
	struct zte_pon_shm snap;
	bool has_shm = false;
	uint64_t now_ms = rpc_mono_ms();
	uint64_t t0_ns = 0ULL, t1_ns = 0ULL;
	struct timespec ts0, ts1;
	void *tbl, *sub, *arr;

	(void)obj;
	(void)method;
	(void)msg;

	if (clock_gettime(CLOCK_MONOTONIC, &ts0) == 0)
		t0_ns = (uint64_t)ts0.tv_sec * 1000000000ULL + (uint64_t)ts0.tv_nsec;

	memset(&snap, 0, sizeof(snap));
	snap.sys_temp_cpu_x10 = -1000;
	snap.sys_temp_wifi24_x10 = -1000;
	snap.sys_temp_wifi5_x10 = -1000;
	snap.npu_conntrack_total = UINT32_MAX;
	snap.npu_conntrack_offload = UINT32_MAX;
	snap.loid_auth_status = 0xffU;
	snap.pond_auth_status = -1;

	if (shm && zte_pon_shm_read_snapshot(shm, &snap) &&
	    snap.mono_ms != 0ULL && now_ms <= snap.mono_ms + 60000ULL) {
		has_shm = true;
		/* Keep zte-pond in 2s live sampling mode while Homepage is open */
		if (fcntl(g_shm_fd, F_GETFL) & O_RDWR)
			__atomic_store_n(&shm->last_viewer_ms, now_ms, __ATOMIC_RELAXED);
	}

	blob_buf_init(&g_rbuf, 0);

	/* 1. Envelope */
	blobmsg_add_u8(&g_rbuf, "ok", 1);
	blobmsg_add_u64(&g_rbuf, "ts_ms", now_ms);

	/* 2. Device identity & storage */
	{
		char compat[128], model[128], os_desc[128], up_buf[64];
		struct utsname uts;
		uint32_t uptime_sec = 0U;
		uint64_t ovl_free_kb = 0ULL, ovl_total_kb = 0ULL;

		rpc_read_compatible(compat, sizeof(compat), model, sizeof(model));
		rpc_read_os_desc(os_desc, sizeof(os_desc));
		memset(&uts, 0, sizeof(uts));
		(void)uname(&uts);

		if (rpc_read_line("/proc/uptime", up_buf, sizeof(up_buf)))
			uptime_sec = (uint32_t)strtoul(up_buf, NULL, 10);
		else if (has_shm)
			uptime_sec = snap.sys_uptime_sec;

		rpc_read_overlay_kb(&ovl_free_kb, &ovl_total_kb);

		tbl = blobmsg_open_table(&g_rbuf, "device");
		blobmsg_add_string(&g_rbuf, "compatible", compat);
		blobmsg_add_string(&g_rbuf, "model", model);
		blobmsg_add_string(&g_rbuf, "os", os_desc);
		blobmsg_add_string(&g_rbuf, "kernel", uts.release);
		blobmsg_add_u32(&g_rbuf, "uptime_sec", uptime_sec);
		blobmsg_add_u64(&g_rbuf, "overlay_free_kb", ovl_free_kb);
		blobmsg_add_u64(&g_rbuf, "overlay_total_kb", ovl_total_kb);
		blobmsg_close_table(&g_rbuf, tbl);
	}

	/* 3. CPU frequency, governor, per-core live utilization & loadavg */
	{
		uint32_t cpu0_khz, cpu1_khz, min_khz, max_khz;
		char gov[32];
		char load1[16], load5[16], load15[16];
		struct rpc_cpu_pct pct;

		cpu0_khz = (uint32_t)rpc_read_u64(
			"/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq", 0ULL);
		if (cpu0_khz == 0U)
			cpu0_khz = (uint32_t)rpc_read_u64(
				"/sys/devices/system/cpu/cpufreq/policy0/scaling_cur_freq", 0ULL);
		if (cpu0_khz == 0U && has_shm)
			cpu0_khz = snap.sys_cpu_cur_khz;

		cpu1_khz = (uint32_t)rpc_read_u64(
			"/sys/devices/system/cpu/cpu1/cpufreq/scaling_cur_freq", 0ULL);
		if (cpu1_khz == 0U)
			cpu1_khz = cpu0_khz;

		min_khz = (uint32_t)rpc_read_u64(
			"/sys/devices/system/cpu/cpu0/cpufreq/scaling_min_freq", 0ULL);
		if (min_khz == 0U)
			min_khz = (uint32_t)rpc_read_u64(
				"/sys/devices/system/cpu/cpufreq/policy0/scaling_min_freq", 0ULL);

		max_khz = (uint32_t)rpc_read_u64(
			"/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq", 0ULL);
		if (max_khz == 0U)
			max_khz = (uint32_t)rpc_read_u64(
				"/sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq", 0ULL);
		if (max_khz == 0U && has_shm)
			max_khz = snap.sys_cpu_max_khz;

		if (!rpc_read_line("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor",
				   gov, sizeof(gov)) &&
		    !rpc_read_line("/sys/devices/system/cpu/cpufreq/policy0/scaling_governor",
				   gov, sizeof(gov)))
			rpc_copy_str(gov, sizeof(gov), has_shm ? snap.sys_cpu_gov : "");

		rpc_sample_cpu_pct(now_ms, &pct);
		rpc_read_loadavg(&snap, has_shm, load1, load5, load15);

		tbl = blobmsg_open_table(&g_rbuf, "cpu");
		blobmsg_add_u32(&g_rbuf, "cpu0_khz", cpu0_khz);
		blobmsg_add_u32(&g_rbuf, "cpu1_khz", cpu1_khz);
		blobmsg_add_u32(&g_rbuf, "min_khz", min_khz);
		blobmsg_add_u32(&g_rbuf, "max_khz", max_khz);
		blobmsg_add_string(&g_rbuf, "governor", gov);
		blobmsg_add_u32(&g_rbuf, "cpu0_pct", pct.cpu0_pct);
		blobmsg_add_u32(&g_rbuf, "cpu1_pct", pct.cpu1_pct);
		blobmsg_add_u32(&g_rbuf, "total_pct", pct.total_pct);
		blobmsg_add_u32(&g_rbuf, "sirq_pct", pct.sirq_pct);
		blobmsg_add_u32(&g_rbuf, "irq_pct", pct.irq_pct);
		blobmsg_add_u32(&g_rbuf, "usr_pct", pct.usr_pct);
		blobmsg_add_u32(&g_rbuf, "sys_pct", pct.sys_pct);
		blobmsg_add_string(&g_rbuf, "load1", load1);
		blobmsg_add_string(&g_rbuf, "load5", load5);
		blobmsg_add_string(&g_rbuf, "load15", load15);
		blobmsg_close_table(&g_rbuf, tbl);
	}

	/* 4. Memory & zRAM */
	{
		struct rpc_mem_info mem;

		rpc_read_memory(&snap, has_shm, &mem);

		tbl = blobmsg_open_table(&g_rbuf, "memory");
		blobmsg_add_u32(&g_rbuf, "total_kb", mem.total_kb);
		blobmsg_add_u32(&g_rbuf, "avail_kb", mem.avail_kb);
		blobmsg_add_u32(&g_rbuf, "used_kb", mem.used_kb);
		blobmsg_add_u32(&g_rbuf, "free_kb", mem.free_kb);
		blobmsg_add_u32(&g_rbuf, "buffers_kb", mem.buffers_kb);
		blobmsg_add_u32(&g_rbuf, "cached_kb", mem.cached_kb);
		blobmsg_add_u32(&g_rbuf, "slab_kb", mem.slab_kb);
		blobmsg_add_u32(&g_rbuf, "used_pct", mem.used_pct);
		blobmsg_add_u32(&g_rbuf, "zram_total_kb", mem.zram_total_kb);
		blobmsg_add_u32(&g_rbuf, "zram_used_kb", mem.zram_used_kb);
		blobmsg_close_table(&g_rbuf, tbl);
	}

	/* 5. Thermal sensors (SoC, Wi-Fi 5G/2.4G, Optical DDM) */
	tbl = blobmsg_open_table(&g_rbuf, "thermal");
	if (has_shm && snap.sys_temp_cpu_x10 > -1000) {
		blobmsg_add_double(&g_rbuf, "soc_c", (double)snap.sys_temp_cpu_x10 / 10.0);
	} else {
		int32_t mdeg = rpc_read_i32("/sys/class/thermal/thermal_zone0/temp", -999999);

		if (mdeg > -100000 && mdeg < 200000) {
			int32_t tenths = (mdeg >= 0) ? ((mdeg + 50) / 100) : ((mdeg - 50) / 100);

			blobmsg_add_double(&g_rbuf, "soc_c", (double)tenths / 10.0);
		} else {
			rpc_add_null(&g_rbuf, "soc_c");
		}
	}
	if (has_shm && snap.sys_temp_wifi5_x10 > -1000)
		blobmsg_add_double(&g_rbuf, "wifi5_c", (double)snap.sys_temp_wifi5_x10 / 10.0);
	else
		rpc_add_null(&g_rbuf, "wifi5_c");
	if (has_shm && snap.sys_temp_wifi24_x10 > -1000)
		blobmsg_add_double(&g_rbuf, "wifi24_c", (double)snap.sys_temp_wifi24_x10 / 10.0);
	else
		rpc_add_null(&g_rbuf, "wifi24_c");
	if (has_shm && snap.opt_valid_ddm)
		blobmsg_add_double(&g_rbuf, "optical_c", (double)snap.opt_temp_x100 / 100.0);
	else
		rpc_add_null(&g_rbuf, "optical_c");
	blobmsg_close_table(&g_rbuf, tbl);

	/* 6. PON optical & registration status */
	tbl = blobmsg_open_table(&g_rbuf, "pon");
	blobmsg_add_u8(&g_rbuf, "present", (has_shm && snap.drv_present != 0U) ? 1 : 0);
	blobmsg_add_string(&g_rbuf, "mode", has_shm ? snap.mode_str : "");
	blobmsg_add_string(&g_rbuf, "state", has_shm ? snap.onu_state_str : "");
	blobmsg_add_u32(&g_rbuf, "state_num", has_shm ? (uint32_t)snap.onu_state_num : 0U);
	if (has_shm && snap.opt_valid_ddm) {
		blobmsg_add_double(&g_rbuf, "rx_dbm", (double)snap.opt_rx_dbm_x100 / 100.0);
		blobmsg_add_double(&g_rbuf, "tx_dbm", (double)snap.opt_tx_dbm_x100 / 100.0);
		blobmsg_add_double(&g_rbuf, "bias_ma", (double)snap.opt_bias_ua10 / 100.0);
	} else {
		rpc_add_null(&g_rbuf, "rx_dbm");
		rpc_add_null(&g_rbuf, "tx_dbm");
		rpc_add_null(&g_rbuf, "bias_ma");
	}
	blobmsg_add_string(&g_rbuf, "olt_vendor", has_shm ? snap.olt_vendor_id : "");
	blobmsg_add_string(&g_rbuf, "vendor", has_shm ? snap.fac_vendor_id : "");
	blobmsg_add_string(&g_rbuf, "onu_id", has_shm ? snap.onu_id_str : "");
	blobmsg_add_u32(&g_rbuf, "eqd", has_shm ? snap.eqd : 0U);
	blobmsg_add_u8(&g_rbuf, "service_ready", (has_shm && snap.service_ready != 0U) ? 1 : 0);
	if (has_shm && snap.loid_auth_status != 0xffU)
		blobmsg_add_u32(&g_rbuf, "loid_auth_status", (uint32_t)snap.loid_auth_status);
	else if (has_shm && snap.pond_auth_status >= 0)
		blobmsg_add_u32(&g_rbuf, "loid_auth_status", (uint32_t)snap.pond_auth_status);
	else
		rpc_add_null(&g_rbuf, "loid_auth_status");
	blobmsg_close_table(&g_rbuf, tbl);

	/* 7. NPU hardware offload & ZX279201 2.5G companion */
	{
		const uint16_t links = snap.npu_zx201_flags;
		const struct zte_pon_shm_port *lan1 = &snap.ports[ZTE_ZX201_LAN1_INDEX];
		bool ct_tot_ok = has_shm && snap.npu_conntrack_total != UINT32_MAX;
		bool ct_hw_ok = has_shm && snap.npu_conntrack_offload != UINT32_MAX;
		uint32_t ct_tot = ct_tot_ok ? snap.npu_conntrack_total : 0U;
		uint32_t ct_hw = ct_hw_ok ? snap.npu_conntrack_offload : 0U;

		tbl = blobmsg_open_table(&g_rbuf, "npu");
		blobmsg_add_u8(&g_rbuf, "offload_enabled", (has_shm && snap.npu_flow_offload != 0U) ? 1 : 0);
		blobmsg_add_u8(&g_rbuf, "hw_offload_enabled", (has_shm && snap.npu_flow_offload_hw != 0U) ? 1 : 0);
		blobmsg_add_u32(&g_rbuf, "fullcone", has_shm ? (uint32_t)snap.npu_fullcone : 0U);
		blobmsg_add_u32(&g_rbuf, "conntrack_hw", ct_hw);
		blobmsg_add_u32(&g_rbuf, "conntrack_total", ct_tot);
		blobmsg_add_u32(&g_rbuf, "zcam_used", has_shm ? snap.npu_zcam_used : 0U);
		if (ct_tot_ok && ct_hw_ok && ct_tot > 0U) {
			double hit = (double)ct_hw * 100.0 / (double)ct_tot;

			if (hit > 100.0)
				hit = 100.0;
			if (hit < 0.0)
				hit = 0.0;
			hit = (double)((uint64_t)(hit * 10.0 + 0.5)) / 10.0;
			blobmsg_add_double(&g_rbuf, "hit_pct", hit);
		} else {
			rpc_add_null(&g_rbuf, "hit_pct");
		}
		rpc_link_flag("zx279201_ready", has_shm && (links & ZTE_ZX201_READY_VALID),
			      snap.npu_zx201_ready != 0U);
		if (has_shm && (links & ZTE_ZX201_SPI_LINKS) && lan1->speed_mbps > 0)
			blobmsg_add_u32(&g_rbuf, "zx279201_speed_mbps", (uint32_t)lan1->speed_mbps);
		else
			rpc_add_null(&g_rbuf, "zx279201_speed_mbps");
		blobmsg_close_table(&g_rbuf, tbl);
	}

	/* 8. Wi-Fi WOE offload & radio operstate */
	{
		struct rpc_wifi_info wifi;

		rpc_read_wifi(&wifi);

		tbl = blobmsg_open_table(&g_rbuf, "wifi");
		blobmsg_add_u8(&g_rbuf, "woe_enabled", wifi.woe_enabled ? 1 : 0);
		blobmsg_add_string(&g_rbuf, "mode", wifi.mode);
		blobmsg_add_u32(&g_rbuf, "stas", wifi.stas);
		blobmsg_add_u8(&g_rbuf, "ap5_up", wifi.ap5_up ? 1 : 0);
		blobmsg_add_u8(&g_rbuf, "ap24_up", wifi.ap24_up ? 1 : 0);
		blobmsg_close_table(&g_rbuf, tbl);
	}

	/* 9. Active WAN throughput & autorate RTT */
	{
		struct rpc_wan_info wan;

		rpc_read_wan(&snap, has_shm, now_ms, &wan);

		tbl = blobmsg_open_table(&g_rbuf, "wan");
		blobmsg_add_string(&g_rbuf, "ifname", wan.ifname);
		blobmsg_add_u8(&g_rbuf, "up", wan.up ? 1 : 0);
		blobmsg_add_u64(&g_rbuf, "rx_bytes", wan.rx_bytes);
		blobmsg_add_u64(&g_rbuf, "tx_bytes", wan.tx_bytes);
		blobmsg_add_u64(&g_rbuf, "rx_bps", wan.rx_bps);
		blobmsg_add_u64(&g_rbuf, "tx_bps", wan.tx_bps);
		if (wan.has_rtt)
			blobmsg_add_double(&g_rbuf, "rtt_ms", wan.rtt_ms);
		else
			rpc_add_null(&g_rbuf, "rtt_ms");
		blobmsg_close_table(&g_rbuf, tbl);
	}

	/* 10. Physical 6-port matrix + USB storage mount */
	arr = blobmsg_open_array(&g_rbuf, "ports");
	if (has_shm) {
		const uint16_t links = snap.npu_zx201_flags;

		for (uint8_t k = 0; k < snap.port_count && k < ZTE_PON_SHM_MAX_PORTS; k++) {
			const struct zte_pon_shm_port *pt = &snap.ports[k];
			bool up_valid;

			if (!pt->present)
				continue;
			up_valid = (k != ZTE_ZX201_LAN1_INDEX) ||
				   !(links & ZTE_ZX201_SPI_LINKS) ||
				   ((links & ZTE_ZX201_PHY_VALID) != 0U);
			sub = blobmsg_open_table(&g_rbuf, NULL);
			blobmsg_add_string(&g_rbuf, "name", pt->name);
			blobmsg_add_string(&g_rbuf, "cap", pt->cap);
			blobmsg_add_u8(&g_rbuf, "up", (up_valid && pt->up != 0U) ? 1 : 0);
			blobmsg_add_u32(&g_rbuf, "speed", pt->speed_mbps > 0 ? (uint32_t)pt->speed_mbps : 0U);
			blobmsg_add_string(&g_rbuf, "duplex", pt->duplex);
			blobmsg_add_u64(&g_rbuf, "rx_bps", pt->rx_bps);
			blobmsg_add_u64(&g_rbuf, "tx_bps", pt->tx_bps);
			blobmsg_add_u64(&g_rbuf, "rx_bytes", pt->rx_bytes);
			blobmsg_add_u64(&g_rbuf, "tx_bytes", pt->tx_bytes);
			blobmsg_close_table(&g_rbuf, sub);
		}
	} else {
		rpc_emit_ports_fallback();
	}
	blobmsg_close_array(&g_rbuf, arr);

	{
		struct rpc_usb_info usb;

		rpc_read_usb_mount(&usb);
		tbl = blobmsg_open_table(&g_rbuf, "usb");
		blobmsg_add_u8(&g_rbuf, "mounted", usb.mounted ? 1 : 0);
		blobmsg_add_string(&g_rbuf, "device", usb.device);
		blobmsg_add_string(&g_rbuf, "mountpoint", usb.mountpoint);
		blobmsg_close_table(&g_rbuf, tbl);
	}

	/* 11. Active LAN clients (ARP + DHCP leases + Wi-Fi STA classification) */
	{
		rpc_read_clients(&g_home_clients);

		tbl = blobmsg_open_table(&g_rbuf, "clients");
		blobmsg_add_u32(&g_rbuf, "total", g_home_clients.total);
		blobmsg_add_u32(&g_rbuf, "wired", g_home_clients.wired);
		blobmsg_add_u32(&g_rbuf, "wireless", g_home_clients.wireless);
		arr = blobmsg_open_array(&g_rbuf, "list");
		for (uint32_t i = 0U; i < g_home_clients.list_count; i++) {
			const struct rpc_client_entry *ce = &g_home_clients.list[i];

			sub = blobmsg_open_table(&g_rbuf, NULL);
			blobmsg_add_string(&g_rbuf, "ip", ce->ip);
			blobmsg_add_string(&g_rbuf, "mac", ce->mac);
			blobmsg_add_string(&g_rbuf, "hostname", ce->hostname);
			blobmsg_add_string(&g_rbuf, "kind", ce->wireless ? "wireless" : "wired");
			blobmsg_close_table(&g_rbuf, sub);
		}
		blobmsg_close_array(&g_rbuf, arr);
		blobmsg_close_table(&g_rbuf, tbl);
	}

	if (clock_gettime(CLOCK_MONOTONIC, &ts1) == 0) {
		t1_ns = (uint64_t)ts1.tv_sec * 1000000000ULL + (uint64_t)ts1.tv_nsec;
		if (t1_ns >= t0_ns)
			blobmsg_add_u32(&g_rbuf, "rpc_us",
					(uint32_t)((t1_ns - t0_ns + 500ULL) / 1000ULL));
	}

	return ubus_send_reply(ctx, req, g_rbuf.head);
}

static const struct ubus_method zte_pon_methods[] = {
	UBUS_METHOD("tick", rpc_zte_pon_tick, rpc_tick_policy),
	UBUS_METHOD_NOARG("snapshot", rpc_zte_pon_snapshot),
	UBUS_METHOD_NOARG("home", rpc_zte_pon_home),
};

static struct ubus_object_type zte_pon_obj_type =
	UBUS_OBJECT_TYPE("zte.pon", zte_pon_methods);

static struct ubus_object zte_pon_obj = {
	.name = "zte.pon",
	.type = &zte_pon_obj_type,
	.methods = zte_pon_methods,
	.n_methods = ARRAY_SIZE(zte_pon_methods),
};

static int rpc_zte_pon_api_init(const struct rpc_daemon_ops *ops,
				struct ubus_context *ctx)
{
	(void)ops;
	return ubus_add_object(ctx, &zte_pon_obj);
}

struct rpc_plugin rpc_plugin = {
	.init = rpc_zte_pon_api_init
};
