# SPDX-License-Identifier: GPL-2.0-only
"""Replay the G100 compatibility backports without changing any host interfaces."""
from pathlib import Path
import os
import re
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
KPATCH = ROOT / "target/linux/zte/patches-7.3"
MSD = ROOT / "package/zte/zte-iptv-msd"


def compile_run(source):
    with tempfile.TemporaryDirectory() as directory:
        target = Path(directory) / "test"
        subprocess.run([os.environ.get("CC", "cc"), "-std=c11", "-D_GNU_SOURCE",
                        "-Wall", "-Wextra", "-Werror", "-I", str(MSD / "src"),
                        "-x", "c", "-", "-o", str(target)], input=source,
                       text=True, check=True, timeout=45)
        subprocess.run([target], check=True, cwd=directory, timeout=12)


def patched(name):
    """Extract a generated file from the real patch series in its actual order."""
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / name
        path.parent.mkdir(parents=True)
        for diff in sorted(KPATCH.glob("*.patch")):
            for block in re.split(r"(?m)(?=^--- (?:a/|/dev/null))",
                                  diff.read_text(errors="replace")):
                if f"+++ b/{name}\n" not in block:
                    continue
                proc = subprocess.run(["patch", "-p1", "-f", "-F0"], input=block,
                                      text=True, cwd=directory, capture_output=True,
                                      timeout=15)
                if proc.returncode:
                    raise AssertionError(f"{diff.name}: {proc.stdout} {proc.stderr}")
        return path.read_text()


def function(src, head):
    start = src.index(head)
    return src[start:src.index("\n}", start) + 2] + "\n"


class G100Upstream(unittest.TestCase):
    def test_pon_software_checksum(self):
        src = patched("drivers/net/ethernet/zte/zx279133-pon.c")
        block = src[src.index("ndev->hw_features ="):src.index("ndev->pcpu_stat_type")]
        compile_run(r"""
#include <assert.h>
#define NETIF_F_HW_TC 1
#define NETIF_F_RXHASH 2
#define NETIF_F_HW_VLAN_CTAG_FILTER 4
#define NETIF_F_RXCSUM 8
#define NETIF_F_SG 16
#define NETIF_F_IP_CSUM 32
#define NETIF_F_IPV6_CSUM 64
int main(void)
{
    for (unsigned int old = 0; old <= 1; old++) {
        struct eth { unsigned int is_zx279132; } e = { old };
        struct pon { struct eth *eth; } p = { &e }, *pon = &p;
        struct dev { unsigned int hw_features, features, vlan_features; } d, *ndev = &d;
""" + block + r"""
        assert(d.hw_features == (old ? 7U : 15U));
        assert(d.features == d.hw_features);
        assert(d.vlan_features == (old ? 0U : 8U));
    }
}
""")

    def test_gc_preserves_teardown_race(self):
        # Run the pre-/post-fix expressions against identical event sequences.
        patch, = KPATCH.glob("761-*.patch")
        lines = patch.read_text().splitlines()
        def expr(sign):
            source = "\n".join(line[1:] for line in lines if line.startswith((sign, " ")))
            return re.search(r"kick_gc\s*=.*?;", source, re.S).group()
        compile_run(r"""
#include <assert.h>
#include <stdbool.h>
enum { FLOW_CLS_REPLACE, FLOW_CLS_STATS, FLOW_CLS_DESTROY };
#define NF_FLOW_TEARDOWN 0
#define test_bit(bit, ptr) (!!(*(ptr) & (1U << (bit))))
static bool kick(int cmd, int teardown, bool after)
{
    struct flow { unsigned flags; } flow = { teardown };
    struct offload { int cmd; struct flow *flow; } o = {cmd, &flow}, *offload = &o;
    bool kick_gc;
    if (after) {
""" + expr("+") + "\n    } else {\n" + expr("-") + r"""
    }
    return kick_gc;
}
int main(void)
{
    for (int cmd = FLOW_CLS_REPLACE; cmd <= FLOW_CLS_DESTROY; cmd++) {
        for (int t = 0; t <= 1; t++) {
            assert(kick(cmd, t, false) == (cmd == FLOW_CLS_DESTROY || t));
            assert(kick(cmd, t, true) == (cmd != FLOW_CLS_DESTROY && t));
        }
    }
}
""")

    def test_reconnect_only_rearms_confirmed_loss(self):
        src = patched("drivers/mfd/zx279201.c")
        program = src[src.index("static int zx201_recover_rj45_pcs("):
                      src.index("static void zx201_cleanup_rj45_notifier(")]
        self.assertIn("of_machine_is_compatible(\"zte,g100s-17n3\")", src)
        self.assertIn("of_machine_is_compatible(\"zte,g100p-17n3-256m\")", src)
        self.assertIn('of_machine_is_compatible("zte,g100p-17n6")', src)
        self.assertNotIn("ZX201_PON_", program)
        cleanup = function(src, "static void zx201_cleanup_rj45_notifier(")
        self.assertLess(cleanup.index("unregister_netdevice_notifier"),
                        cleanup.index("cancel_work_sync"))
        self.assertLess(cleanup.index("cancel_work_sync"), cleanup.index("of_node_put"))
        compile_run(r"""
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <errno.h>
#define BIT(n) (1U << (n))
#define ZX201_INNERPORT_STATUS 0x0b0021
#define ZX201_INNERPORT_XMAC3_LINK BIT(1)
#define ZX201_RJ45_PLL_STATUS 0x0800cc
#define ZX201_RJ45_PLL_LOCK 7U
#define ZX201_RJ45_UNI_CTRL 0x080054
#define PHY_INTERFACE_MODE_2500BASEX 4
#define NETDEV_CHANGE 1
#define NETDEV_DOWN 2
#define NETDEV_UP 3
#define NOTIFY_DONE 0
struct notifier_block { int unused; };
struct work_struct { int scheduled; };
struct node { int unused; };
struct regmap { int up, err, verify_err, writes, locked, reads, pll_down; };
struct net_device { struct phy_device *phydev; int running, carrier; };
struct phy_device {
    struct { struct { struct node *of_node; } dev; } mdio;
    int lock, link, interface;
    struct net_device *attached_dev;
};
struct zx201_bus {
    struct regmap *regmap;
    struct node *rj45_phy_np;
    struct notifier_block netdev_nb;
    struct work_struct rj45_sync_work;
    int rj45_link_dropped;
};
static struct phy_device phy;
static struct phy_device *of_phy_find_device(struct node *np)
{
    return np == phy.mdio.dev.of_node ? &phy : NULL;
}
static int atomic_xchg(int *v, int n) { int old = *v; *v = n; return old; }
#define atomic_read(v) (*(v))
#define atomic_set(v,n) (*(v) = (n))
#define mutex_lock(p) assert(!(*(p))++)
#define mutex_unlock(p) assert(!(--(*(p))))
#define put_device(d) ((void)0)
#define container_of(p,t,f) ((t *)((char *)(p)-offsetof(t,f)))
#define netdev_notifier_info_to_dev(p) (p)
#define netif_running(d) ((d)->running)
#define netif_carrier_ok(d) ((d)->carrier)
#define schedule_work(w) ((w)->scheduled++)
#define dev_warn_ratelimited(...) ((void)0)
#define usleep_range(a,b) ((void)0)
#define regmap_read_poll_timeout(m,r,v,cond,p,t) \
    (assert(!phy.lock), ++(m)->reads, (v) = (r) == ZX201_RJ45_PLL_STATUS ? \
     ((m)->pll_down ? 0 : 7U) : ((m)->up ? 2U : 0), \
     ((m)->err ? (m)->err : ((cond) ? 0 : -ETIMEDOUT)))
static int regmap_read(struct regmap *map, int reg, unsigned *v)
{
    assert(!phy.lock && reg == ZX201_INNERPORT_STATUS);
    *v = map->up ? 2U : 0;
    return map->verify_err;
}
static int regmap_clear_bits(struct regmap *map, int reg, unsigned bits)
{
    assert(!phy.lock && !map->writes && reg == ZX201_RJ45_UNI_CTRL && bits == 1);
    map->writes++;
    return 0;
}
static int regmap_set_bits(struct regmap *map, int reg, unsigned bits)
{
    assert(!phy.lock && map->writes == 1 && reg == ZX201_RJ45_UNI_CTRL && bits == 1);
    map->writes++;
    map->up = 1;
    return 0;
}
""" + program + r"""
int main(void)
{
    struct node node = {0}, foreign = {0};
    struct regmap regs = {.up = 1};
    struct net_device net = {.phydev = &phy, .running = 1, .carrier = 1};
    struct zx201_bus bus = {.rj45_phy_np = &node, .regmap = &regs};
    phy.attached_dev = &net;
    phy.interface = PHY_INTERFACE_MODE_2500BASEX;
    phy.link = true;
    phy.mdio.dev.of_node = &foreign;
    zx201_netdev_event(&bus.netdev_nb, NETDEV_DOWN, &net);
    assert(!bus.rj45_link_dropped);
    phy.mdio.dev.of_node = &node;
    zx201_netdev_event(&bus.netdev_nb, NETDEV_DOWN, &net);
    assert(bus.rj45_link_dropped && !bus.rj45_sync_work.scheduled);
    zx201_netdev_event(&bus.netdev_nb, NETDEV_UP, &net);
    assert(bus.rj45_sync_work.scheduled && !regs.reads);
    zx201_rj45_sync_work_fn(&bus.rj45_sync_work);
    assert(!bus.rj45_link_dropped && !regs.writes && regs.reads == 1);
    net.carrier = 0;
    zx201_netdev_event(&bus.netdev_nb, NETDEV_CHANGE, &net);
    assert(bus.rj45_link_dropped);
    net.carrier = 1;
    phy.link = false;
    regs.up = 0;
    zx201_rj45_sync_work_fn(&bus.rj45_sync_work);
    assert(bus.rj45_link_dropped && !regs.writes);
    phy.link = true;
    regs.err = -EIO;
    zx201_rj45_sync_work_fn(&bus.rj45_sync_work);
    assert(bus.rj45_link_dropped && !regs.writes);
    regs.err = regs.verify_err = -ETIMEDOUT;
    zx201_rj45_sync_work_fn(&bus.rj45_sync_work);
    assert(bus.rj45_link_dropped && !regs.writes);
    regs.err = regs.verify_err = 0;
    zx201_rj45_sync_work_fn(&bus.rj45_sync_work);
    assert(!bus.rj45_link_dropped && regs.up && regs.writes == 2);
    zx201_rj45_sync_work_fn(&bus.rj45_sync_work);
    assert(regs.writes == 2);
    regs = (struct regmap){.pll_down = 1};
    bus.rj45_link_dropped = 1;
    zx201_rj45_sync_work_fn(&bus.rj45_sync_work);
    assert(bus.rj45_link_dropped && regs.writes == 2);
}
""")

    def test_iptv_disabled_and_interface_guards(self):
        subprocess.run(["sh", "-n", MSD / "files/zte-iptv-msd.init"], check=True)
        cfg = (MSD / "files/zte-iptv-msd.config").read_text()
        self.assertIn("option enabled '0'", cfg)
        self.assertIn("option igmp_iface 'auto'", cfg)
        src = (MSD / "files/zte-iptv-msd.init").read_text()
        self.assertIn('is_public_wan_dev "$idev"', src)
        self.assertIn('is_public_wan_dev "$igmp_dev"', src)

    @unittest.skipUnless(sys.platform.startswith("linux"), "the daemon uses Linux epoll")
    def test_iptv_socketpair_ring_and_batch(self):
        # Link the complete daemon; no service, host interface or IP socket.
        compile_run(r"""
#include <assert.h>
#define main msd_entrypoint
#include "zte_iptv_msd.c"
#undef main
int main(void)
{
    static struct msd_ctx ctx;
    struct channel_hub *hub = &ctx.hubs[0];
    struct http_client *first = &ctx.clients[0], *second = &ctx.clients[1];
    uint8_t ring[1024] = {0}, packet[188] = {0x47}, got[192];
    int fd[2], src[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, fd) == 0);
    assert(socketpair(AF_UNIX, SOCK_DGRAM, 0, src) == 0);
    ctx.ep_fd = -1;
    *hub = (struct channel_hub){.used = true, .ctx = &ctx, .ring = ring,
        .ring_size = sizeof(ring), .ring_mask = 1023, .write_pos = 1000,
        .mcast_fd = src[1], .mcast_gen = 1};
    first->read_pos = 1000;
    first->used = true;
    first->fd = fd[0];
    first->mode = CLI_HUB_STREAM;
    first->ctx = &ctx;
    memcpy(first->hdr_buf, "TEST", 4);
    first->hdr_len = 4;
    hub_attach_client(hub, first);
    hub_attach_client(hub, second);
    assert(hub->clients_head == second && first->hub_prev == second);
    hub_detach_client(hub, second);
    assert(hub->client_count == 1 && !first->hub_prev && !second->hub);
    init_rx_batch();
    assert(send(src[0], packet, sizeof(packet), 0) == sizeof(packet));
    hub_on_udp_readable(hub, src[1], false);
    assert(hub->pending_tx_bytes == sizeof(packet) && ctx.pending_flush_hubs == 1);
    assert(first->read_pos == 1000);
    hub->pending_since_ms = 0; /* force deterministic time expiry */
    assert(flush_pending_hubs(&ctx, true) == 1000);
    assert(!ctx.pending_flush_hubs && !hub->pending_tx_bytes);
    assert(recv(fd[1], got, sizeof(got), MSG_DONTWAIT) == sizeof(got));
    assert(!memcmp(got, "TEST", 4) && !memcmp(got + 4, packet, sizeof(packet)));
    assert(first->bytes_sent == sizeof(packet) && first->read_pos == hub->write_pos);
    /* Crossing one quarter of this small ring flushes the entire batch. */
    assert(send(src[0], packet, sizeof(packet), 0) == sizeof(packet));
    assert(send(src[0], packet, sizeof(packet), 0) == sizeof(packet));
    hub_on_udp_readable(hub, src[1], false);
    assert(!hub->pending_tx_bytes && first->bytes_sent == 3 * sizeof(packet));
    assert(ep_token_gen(ep_make_token(EP_CLIENT_HTTP, 1, 9)) == 9);
    assert(ep_token_gen(ep_make_token(EP_CLIENT_HTTP, 1, 10)) != 9);
    close(fd[0]); close(fd[1]); close(src[0]); close(src[1]);
}
""")


if __name__ == "__main__":
    unittest.main()
