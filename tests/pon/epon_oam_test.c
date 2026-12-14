/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Offline wire-level regression test for CTC 3.0 10G-EPON Sym OAM engine
 * (Issue #7: Passive IEEE discovery -> 2-stage CTC 0x30 7-byte confirm ->
 *  CTC Auth 0x05 -> 9-byte Triple Churning 0x09 -> 54B ONU-SN / Cap-1/2/3 /
 *  IEEE FEC -> Port VLAN c7/0021 with 0x37 object context + keepalive).
 */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <assert.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#include "zte_pond.h"

/* Minimal stubs required by epon_oam.c without pulling in daemon main.c */
static uint64_t g_fake_now_ms = 10000ULL;

uint64_t zte_mono_ms(void)
{
	return g_fake_now_ms;
}

void zte_secure_zero(void *ptr, size_t len)
{
	volatile uint8_t *p = (volatile uint8_t *)ptr;

	while (len--)
		*p++ = 0;
}

const char *zte_auth_meaning_str(int status)
{
	switch (status) {
	case 1: return "authenticated";
	case 2: return "loid_not_found";
	case 3: return "password_error";
	default: return "unknown";
	}
}

void zte_pond_log_event(struct zte_pond_ctx *ctx, const char *type,
			const char *fmt, ...)
{
	(void)ctx;
	(void)type;
	(void)fmt;
}

void zte_pond_log_event_prio(struct zte_pond_ctx *ctx, int prio,
			     const char *type, const char *fmt, ...)
{
	(void)ctx;
	(void)prio;
	(void)type;
	(void)fmt;
}

static uint16_t rd_be16(const uint8_t *p)
{
	return (uint16_t)(((uint16_t)p[0] << 8) | p[1]);
}

static uint32_t rd_be32(const uint8_t *p)
{
	return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) |
	       ((uint32_t)p[2] << 8) | p[3];
}

static size_t build_olt_oam(uint8_t *out, uint16_t flags, uint8_t code,
			    const uint8_t *body, size_t body_len)
{
	static const uint8_t slow_mac[6] = { 0x01, 0x80, 0xc2, 0x00, 0x00, 0x02 };
	static const uint8_t olt_mac[6] = { 0x00, 0x25, 0x9e, 0x11, 0x22, 0x33 };
	size_t len = 18U + body_len;

	memset(out, 0, len < 64U ? 64U : len);
	memcpy(out + 0, slow_mac, 6);
	memcpy(out + 6, olt_mac, 6);
	out[12] = 0x88U;
	out[13] = 0x09U;
	out[14] = 0x03U;
	out[15] = (uint8_t)(flags >> 8);
	out[16] = (uint8_t)(flags & 0xffU);
	out[17] = code;
	if (body && body_len)
		memcpy(out + 18, body, body_len);
	return len < 64U ? 64U : len;
}

static size_t read_tx_frame(int peer_fd, uint8_t *buf, size_t cap)
{
	ssize_t n = recv(peer_fd, buf, cap, MSG_DONTWAIT);

	assert(n >= 64);
	assert(buf[12] == 0x88U && buf[13] == 0x09U && buf[14] == 0x03U);
	return (size_t)n;
}

int main(void)
{
	int fds[2];
	struct zte_pond_ctx *ctx;
	uint8_t rx[256], tx[512], body[128];
	size_t rx_len, tx_len, off;

	assert(socketpair(AF_UNIX, SOCK_DGRAM, 0, fds) == 0);
	ctx = calloc(1, sizeof(*ctx));
	assert(ctx != NULL);

	ctx->pon_fd = fds[0];
	ctx->oam_fd = -1;
	ctx->auth_status = -1;
	ctx->last_onu_state = 5U;
	ctx->cfg.pon_mode = ZTE_PON_MODE_10GEPON_SYM;
	snprintf(ctx->cfg.oam_profile, sizeof(ctx->cfg.oam_profile), "ctc");
	snprintf(ctx->cfg.epon_auth_mode, sizeof(ctx->cfg.epon_auth_mode), "auto");
	ctx->cfg.ctc_oui[0] = 0x11U;
	ctx->cfg.ctc_oui[1] = 0x11U;
	ctx->cfg.ctc_oui[2] = 0x11U;
	ctx->cfg.ge_ports = 4U;
	snprintf(ctx->cfg.vendor_id, sizeof(ctx->cfg.vendor_id), "ZTEG");
	snprintf(ctx->cfg.onu_model, sizeof(ctx->cfg.onu_model), "17N6");
	snprintf(ctx->cfg.equipment_id, sizeof(ctx->cfg.equipment_id), "G100P-17N6");
	snprintf(ctx->cfg.hw_ver, sizeof(ctx->cfg.hw_ver), "V3.0");
	snprintf(ctx->cfg.sw_ver_a, sizeof(ctx->cfg.sw_ver_a), "V2.0.0P6T1");
	snprintf(ctx->cfg.loid, sizeof(ctx->cfg.loid), "TESTLOID0001");
	snprintf(ctx->cfg.loid_passwd, sizeof(ctx->cfg.loid_passwd), "PASS1234");
	ctx->local_mac[0] = 0x02U;
	ctx->local_mac[5] = 0x77U;
	zte_oam_reset_state(ctx);

	static const uint8_t olt_local_tlv[16] = {
		0x01, 16, 0x01, 0x00, 0x02, 0x00, 0x15, 0x05, 0xee,
		0x11, 0x11, 0x11, 0x00, 0x01, 0x02, 0x03
	};

	/* 1. OLT ACTIVE_SEND_LOCAL (0x0008) -> ONU replies 0x0028, State=0x06, Config=0x14 */
	memset(body, 0, sizeof(body));
	memcpy(body, olt_local_tlv, 16);
	rx_len = build_olt_oam(rx, 0x0008U, 0x00U, body, 17);
	zte_oam_process_frame(ctx, rx, rx_len);
	tx_len = read_tx_frame(fds[1], tx, sizeof(tx));
	assert(tx_len >= 64U);
	assert(rd_be16(&tx[15]) == 0x0028U);
	assert(tx[17] == 0x00U);
	assert(tx[18] == 0x01U && tx[19] == 16U);
	assert(tx[18 + 5] == 0x06U); /* Parser/Mux Discard while Evaluating */
	assert(tx[18 + 6] == 0x14U); /* Passive + LinkEvents + VarRetrieval */
	assert(tx[18 + 16] == 0x02U && tx[18 + 17] == 16U); /* Echoed Remote TLV */
	assert(tx[18 + 32] == 0x00U); /* No 0xfe TLV during IEEE Evaluating */

	/* 2. OLT CTC Ext Offer (0x0050 + 0xfe Version=0x00) -> ONU 19B Offer (Version=0x00) */
	off = 0;
	memcpy(&body[off], olt_local_tlv, 16); off += 16;
	body[off++] = 0xfeU; body[off++] = 11U;
	body[off++] = 0x11U; body[off++] = 0x11U; body[off++] = 0x11U;
	body[off++] = 0x01U; body[off++] = 0x00U;
	body[off++] = 0x11U; body[off++] = 0x11U; body[off++] = 0x11U; body[off++] = 0x30U;
	body[off++] = 0x00U;
	rx_len = build_olt_oam(rx, 0x0050U, 0x00U, body, off);
	zte_oam_process_frame(ctx, rx, rx_len);
	tx_len = read_tx_frame(fds[1], tx, sizeof(tx));
	assert(rd_be16(&tx[15]) == 0x0050U);
	assert(tx[18 + 5] == 0x00U); /* State FWD */
	assert(tx[18 + 32] == 0xfeU && tx[18 + 33] == 19U);
	assert(tx[18 + 32 + 5] == 0x01U && tx[18 + 32 + 6] == 0x00U); /* Offer Version=0 */

	/* 3. OLT CTC 3.0 Confirm (7B 0xfe Version=0x30) -> ONU exact 7B Confirm ACK */
	off = 0;
	memcpy(&body[off], olt_local_tlv, 16); off += 16;
	body[off++] = 0xfeU; body[off++] = 7U;
	body[off++] = 0x11U; body[off++] = 0x11U; body[off++] = 0x11U;
	body[off++] = 0x01U; body[off++] = 0x30U;
	body[off++] = 0x00U;
	rx_len = build_olt_oam(rx, 0x0050U, 0x00U, body, off);
	zte_oam_process_frame(ctx, rx, rx_len);
	tx_len = read_tx_frame(fds[1], tx, sizeof(tx));
	assert(ctx->oam_discovery_complete && ctx->oam_ctc_supported);
	assert(ctx->oam_ctc_version == 0x30U);
	assert(tx[18 + 32] == 0xfeU && tx[18 + 33] == 7U);
	assert(tx[18 + 32 + 5] == 0x01U && tx[18 + 32 + 6] == 0x30U);
	assert(tx[18 + 32 + 7] == 0x00U); /* End-of-TLV immediately after 7B confirm */

	/* 4. CTC LOID Auth Request (Opcode 0x05) -> 44B Response + Auth Success (0x03) */
	static const uint8_t auth_req[] = { 0x11, 0x11, 0x11, 0x05, 0x01, 0x00, 0x01, 0x01 };
	rx_len = build_olt_oam(rx, 0x0050U, 0xfeU, auth_req, sizeof(auth_req));
	zte_oam_process_frame(ctx, rx, rx_len);
	tx_len = read_tx_frame(fds[1], tx, sizeof(tx));
	assert(tx[17] == 0xfeU && tx[21] == 0x05U && tx[22] == 0x02U);
	assert(rd_be16(&tx[23]) == 37U && tx[25] == 0x01U);
	assert(memcmp(&tx[26], "TESTLOID0001", 12) == 0);
	assert(memcmp(&tx[50], "PASS1234", 8) == 0);

	/* Unsupported Auth_Type -> 9B CTC NAK (desire=0x01 LOID) */
	static const uint8_t auth_req_unk[] = { 0x11, 0x11, 0x11, 0x05, 0x01, 0x00, 0x01, 0x03 };
	rx_len = build_olt_oam(rx, 0x0050U, 0xfeU, auth_req_unk, sizeof(auth_req_unk));
	zte_oam_process_frame(ctx, rx, rx_len);
	tx_len = read_tx_frame(fds[1], tx, sizeof(tx));
	assert(tx[21] == 0x05U && tx[22] == 0x02U && rd_be16(&tx[23]) == 2U);
	assert(tx[25] == 0x02U && tx[26] == 0x01U);

	/* Auth Success (Length=0) -> auth_status=1, service_ready=true */
	static const uint8_t auth_ok[] = { 0x11, 0x11, 0x11, 0x05, 0x03, 0x00, 0x00 };
	rx_len = build_olt_oam(rx, 0x0050U, 0xfeU, auth_ok, sizeof(auth_ok));
	zte_oam_process_frame(ctx, rx, rx_len);
	assert(ctx->auth_status == 1 && ctx->service_ready);
	assert(strcmp(ctx->backend_state, "ready") == 0);

	/* 5. CTC Triple Churning (Opcode 0x09) -> 9-byte key for 10G-EPON Sym */
	static const uint8_t churn_req[] = { 0x11, 0x11, 0x11, 0x09, 0x00, 0x00 };
	rx_len = build_olt_oam(rx, 0x0050U, 0xfeU, churn_req, sizeof(churn_req));
	zte_oam_process_frame(ctx, rx, rx_len);
	tx_len = read_tx_frame(fds[1], tx, sizeof(tx));
	assert(tx[17] == 0xfeU && tx[21] == 0x09U && tx[22] == 0x01U && tx[23] == 0x01U);
	assert(memcmp(&tx[24], ctx->oam_churning_key, 9) == 0);
	assert(ctx->oam_churning_valid && ctx->oam_churning_cnt == 1U);

	/* 6. CTC 3.0 Extended Variable Get: ONU-SN (54B), Cap-1 (26B), Cap-2 (16B), Cap-3 (3B), FEC (4B) */
	static const uint8_t get_req[] = {
		0x11, 0x11, 0x11, 0x01,
		0xc7, 0x00, 0x01,
		0xc7, 0x00, 0x04,
		0xc7, 0x00, 0x07,
		0xc7, 0x00, 0x0c,
		0x07, 0x01, 0x39,
		0x00
	};
	rx_len = build_olt_oam(rx, 0x0050U, 0xfeU, get_req, sizeof(get_req));
	zte_oam_process_frame(ctx, rx, rx_len);
	tx_len = read_tx_frame(fds[1], tx, sizeof(tx));
	assert(tx[17] == 0xfeU && tx[21] == 0x02U);
	off = 22U;
	assert(tx[off] == 0xc7U && rd_be16(&tx[off + 1]) == 0x0001U && tx[off + 3] == 54U);
	assert(memcmp(&tx[off + 4], "ZTEG17N6", 8) == 0);
	assert(memcmp(&tx[off + 4 + 38], "G100P-17N6", 10) == 0);
	off += 4U + 54U;
	assert(tx[off] == 0xc7U && rd_be16(&tx[off + 1]) == 0x0004U && tx[off + 3] == 26U);
	off += 4U + 26U;
	assert(tx[off] == 0xc7U && rd_be16(&tx[off + 1]) == 0x0007U && tx[off + 3] == 16U);
	assert(rd_be32(&tx[off + 4]) == 1U); /* HGU */
	off += 4U + 16U;
	assert(tx[off] == 0xc7U && rd_be16(&tx[off + 1]) == 0x000cU && tx[off + 3] == 3U);
	off += 4U + 3U;
	assert(tx[off] == 0x07U && rd_be16(&tx[off + 1]) == 0x0139U && tx[off + 3] == 4U);
	assert(rd_be32(&tx[off + 4]) == 2U); /* aFECAbility = Supported */

	/* 7. CTC Extended Variable Set: 0x37 context echo + Port VLAN c7/0021 Tag VID 1213 */
	static const uint8_t set_req[] = {
		0x11, 0x11, 0x11, 0x03,
		0x37, 0x00, 0x01, 0x04, 0x01, 0x00, 0x00, 0x01,
		0xc7, 0x00, 0x21, 0x05, 0x01, 0x81, 0x00, 0x04, 0xbd,
		0x00
	};
	rx_len = build_olt_oam(rx, 0x0050U, 0xfeU, set_req, sizeof(set_req));
	zte_oam_process_frame(ctx, rx, rx_len);
	tx_len = read_tx_frame(fds[1], tx, sizeof(tx));
	assert(tx[17] == 0xfeU && tx[21] == 0x04U);
	assert(tx[22] == 0x37U && rd_be16(&tx[23]) == 0x0001U && tx[25] == 0x04U);
	assert(tx[30] == 0xc7U && rd_be16(&tx[31]) == 0x0021U && tx[33] == 0x80U);
	assert(ctx->flow_count == 1U && ctx->vlan_rule_count == 1U);
	assert(ctx->flows[0].uni_vid == 1213U && ctx->flows[0].ani_vid == 1213U);
	assert(ctx->unicast_vid_cnt == 1U && ctx->unicast_vids[0] == 1213U);

	/* 8. Periodic keepalive carries cached Remote Info TLV (0x02) */
	g_fake_now_ms += 1500ULL;
	zte_oam_periodic(ctx, g_fake_now_ms);
	tx_len = read_tx_frame(fds[1], tx, sizeof(tx));
	assert(rd_be16(&tx[15]) == 0x0050U && tx[17] == 0x00U);
	assert(tx[18 + 16] == 0x02U && tx[18 + 17] == 16U);

	close(fds[0]);
	close(fds[1]);
	free(ctx);
	return 0;
}
