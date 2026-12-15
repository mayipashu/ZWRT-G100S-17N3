#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Always-on host unit tests for EHT160 background_radar safety guard and P2-1 (mt76-tx CPU1 pin)."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
WIFI_MESH_96 = ROOT / "target/linux/zte/zx279133/base-files/etc/uci-defaults/96-g100s-wifi-mesh"
LOWLAT_INIT = ROOT / "target/linux/zte/zx279133/base-files/etc/init.d/g100s-lowlat"
HOTPLUG_FW4 = ROOT / "target/linux/zte/zx279133/base-files/etc/hotplug.d/net/99-zte-wifi-fw4"
HOTPLUG_IEEE80211 = ROOT / "target/linux/zte/zx279133/base-files/etc/hotplug.d/ieee80211/99-g100s-lowlat"


class Wifi160DefaultsAndLowlatTests(unittest.TestCase):
    def run_96_mesh(self, wireless_kv: dict, modes: str = "EHT160"):
        with tempfile.TemporaryDirectory(prefix="mesh96-") as tmp:
            root = Path(tmp)
            for sub in ("etc/config", "proc/device-tree", "tmp/.uci", "bin"):
                (root / sub).mkdir(parents=True, exist_ok=True)
            (root / "proc/device-tree/compatible").write_bytes(b"zte,g100s-17n3\0zte,zx279133\0")
            (root / "etc/config/wireless").write_text("config wifi-device 'radio0'\n", encoding="utf-8")
            (root / "etc/board.json").write_text("{}\n", encoding="utf-8")
            (root / "phy").write_text("test/phy\n", encoding="utf-8")
            (root / "modes").write_text(modes + "\n", encoding="utf-8")

            state = root / "uci_state.txt"
            lines = [f"{k}={v}" for k, v in wireless_kv.items()]
            state.write_text("\n".join(lines) + "\n", encoding="utf-8")

            uci_bin = root / "bin/uci"
            uci_bin.write_text(
                f"""#!/bin/sh
[ "$1" = "-q" ] && shift
STATE="{state}"
case "$1" in
    show)
        grep "^$2\\." "$STATE" 2>/dev/null || true
        ;;
    get)
        awk -F= -v k="$2" '$1==k {{val=substr($0, length(k)+2)}} END {{if (val!="") print val}}' "$STATE"
        ;;
    set)
        key="${{2%%=*}}"
        val="${{2#*=}}"
        awk -F= -v k="$key" '$1!=k' "$STATE" > "$STATE.tmp"
        printf '%s=%s\\n' "$key" "$val" >> "$STATE.tmp"
        mv "$STATE.tmp" "$STATE"
        ;;
    commit)
        exit 0
        ;;
esac
""",
                encoding="utf-8",
            )
            uci_bin.chmod(0o755)

            jf_bin = root / "bin/jsonfilter"
            jf_bin.write_text(
                '#!/bin/sh\ncase "$4" in *.path) cat ./phy;; *) cat ./modes;; esac\n',
                encoding="utf-8",
            )
            jf_bin.chmod(0o755)

            script = WIFI_MESH_96.read_text(encoding="utf-8")
            for prefix in ("/etc/", "/rom/", "/sys/", "/proc/", "/sbin/", "/tmp/"):
                script = script.replace(prefix, "./" + prefix[1:])
            env = dict(os.environ, PATH=f"{root / 'bin'}:{os.environ['PATH']}")
            subprocess.run(["sh", "-c", script], cwd=root, env=env, check=True, timeout=8)

            out = {}
            for line in state.read_text(encoding="utf-8").splitlines():
                if "=" in line:
                    k, v = line.split("=", 1)
                    out[k] = v
            return out

    def factory_wireless(self):
        return {
            "wireless.radio0": "wifi-device",
            "wireless.radio0.type": "mac80211",
            "wireless.radio0.band": "2g",
            "wireless.radio0.channel": "1",
            "wireless.radio0.path": "test/phy",
            "wireless.radio0.htmode": "EHT20",
            "wireless.default_radio0": "wifi-iface",
            "wireless.default_radio0.device": "radio0",
            "wireless.default_radio0.mode": "ap",
            "wireless.default_radio0.ssid": "OpenWrt",
            "wireless.default_radio0.encryption": "none",
            "wireless.default_radio0.disabled": "1",
            "wireless.radio1": "wifi-device",
            "wireless.radio1.type": "mac80211",
            "wireless.radio1.band": "5g",
            "wireless.radio1.channel": "36",
            "wireless.radio1.path": "test/phy",
            "wireless.radio1.htmode": "EHT80",
            "wireless.default_radio1": "wifi-iface",
            "wireless.default_radio1.device": "radio1",
            "wireless.default_radio1.mode": "ap",
            "wireless.default_radio1.ssid": "OpenWrt",
            "wireless.default_radio1.encryption": "none",
            "wireless.default_radio1.disabled": "1",
        }

    def test_eht160_keeps_background_radar_unset_for_cn_dfs_boot_safety(self):
        # CN has zero non-DFS 160 MHz channels; enabling background_radar on ch36 EHT160
        # hits hostapd dfs.c:960 (dfs_set_valid_channel skip_radar=1 -> NULL) and
        # mt7996/main.c:2664-2671 (primary ch36 lacks IEEE80211_CHAN_RADAR), aborting 5 GHz AP startup.
        out = self.run_96_mesh(self.factory_wireless())
        self.assertEqual(out.get("wireless.radio1.htmode"), "EHT160")
        self.assertNotIn("wireless.radio1.background_radar", out)
        self.assertNotIn("wireless.radio0.background_radar", out)
        self.assertEqual(out.get("system.@system[0].g100s_wifi_mesh_init"), "1")

    def test_non_eht160_does_not_enable_background_radar(self):
        out = self.run_96_mesh(self.factory_wireless(), modes="EHT80")
        self.assertEqual(out.get("wireless.radio1.htmode"), "EHT80")
        self.assertNotIn("wireless.radio1.background_radar", out)

    def test_lowlat_pins_mt76_tx_threads_to_cpu1_and_skips_cleanly(self):
        subprocess.run(["sh", "-n", str(LOWLAT_INIT)], check=True)
        with tempfile.TemporaryDirectory(prefix="lowlat-tx-") as tmp:
            root = Path(tmp)
            proc = root / "proc"
            bin_dir = root / "bin"
            proc.mkdir()
            bin_dir.mkdir()
            (proc / "cpuinfo").write_text("processor\t: 0\nprocessor\t: 1\n", encoding="utf-8")

            def mk_proc(pid: int, comm: str, cmdline: bytes = b""):
                pdir = proc / str(pid)
                pdir.mkdir()
                (pdir / "comm").write_text(comm + "\n", encoding="utf-8")
                (pdir / "cmdline").write_bytes(cmdline)

            mk_proc(412, "mt76-tx phy0")
            mk_proc(413, "mt76-tx phy1")
            mk_proc(500, "mt76-tx-user", b"/usr/bin/mt76-tx-user\0")
            mk_proc(600, "ksoftirqd/1")
            mk_proc(700, "hostapd", b"/usr/sbin/hostapd\0")

            log = root / "taskset.log"
            ts = bin_dir / "taskset"
            ts.write_text(f'#!/bin/sh\nprintf "%s\\n" "$*" >> "{log}"\n', encoding="utf-8")
            ts.chmod(0o755)

            env = dict(os.environ, PATH=f"{bin_dir}:/usr/bin:/bin")
            # 1) Pin mt76-tx* kernel threads with mask 2 (CPU1)
            subprocess.run(
                [
                    "sh",
                    "-c",
                    f'LOWLAT_PROC_ROOT="{proc}"\n. "{LOWLAT_INIT}"\nlowlat_pin_wifi_threads 2\n',
                ],
                env=env,
                check=True,
            )
            calls = sorted(log.read_text(encoding="utf-8").splitlines())
            self.assertEqual(calls, ["-p 2 412", "-p 2 413"])

            # 2) Restore to all CPUs (mask 3 on dual-core) on stop
            log.write_text("", encoding="utf-8")
            subprocess.run(
                [
                    "sh",
                    "-c",
                    f'LOWLAT_PROC_ROOT="{proc}"\n. "{LOWLAT_INIT}"\nlowlat_pin_wifi_threads all\n',
                ],
                env=env,
                check=True,
            )
            calls = sorted(log.read_text(encoding="utf-8").splitlines())
            self.assertEqual(calls, ["-p 3 412", "-p 3 413"])

            # 3) Missing taskset exits 0 silently
            res = subprocess.run(
                [
                    "sh",
                    "-c",
                    f'LOWLAT_PROC_ROOT="{proc}"\n. "{LOWLAT_INIT}"\nlowlat_pin_wifi_threads 2\n',
                ],
                env={"PATH": "/usr/bin:/bin"},
                capture_output=True,
                text=True,
            )
            self.assertEqual(res.returncode, 0, res.stderr)

            # 4) Absent mt76-tx* processes exits 0 silently
            empty_proc = root / "empty_proc"
            empty_proc.mkdir()
            (empty_proc / "cpuinfo").write_text("processor\t: 0\nprocessor\t: 1\n", encoding="utf-8")
            log.write_text("", encoding="utf-8")
            res2 = subprocess.run(
                [
                    "sh",
                    "-c",
                    f'LOWLAT_PROC_ROOT="{empty_proc}"\n. "{LOWLAT_INIT}"\nlowlat_pin_wifi_threads 2\n',
                ],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(res2.returncode, 0, res2.stderr)
            self.assertEqual(log.read_text(encoding="utf-8"), "")

            # 5) Primary zte-core cpupin path pins without touching taskset
            zc_log = root / "zte-core.log"
            zc = bin_dir / "zte-core"
            zc.write_text(f'#!/bin/sh\nprintf "%s\\n" "$*" >> "{zc_log}"\n', encoding="utf-8")
            zc.chmod(0o755)
            log.write_text("", encoding="utf-8")
            subprocess.run(
                [
                    "sh",
                    "-c",
                    f'LOWLAT_PROC_ROOT="{proc}"\nLOWLAT_ZTE_CORE="{zc}"\n'
                    f'. "{LOWLAT_INIT}"\nlowlat_pin_wifi_threads 2\nlowlat_pin_wifi_threads all\n',
                ],
                env=env,
                check=True,
            )
            self.assertEqual(
                zc_log.read_text(encoding="utf-8").splitlines(),
                [
                    f"cpupin --proc-root {proc} --cpu 1 --kthread-only --comm mt76-tx*",
                    f"cpupin --proc-root {proc} --cpu all --kthread-only --comm mt76-tx*",
                ],
            )
            self.assertEqual(log.read_text(encoding="utf-8"), "")

    def test_ieee80211_and_net_hotplug_trigger_lowlat_reload(self):
        for script in (HOTPLUG_IEEE80211, HOTPLUG_FW4):
            subprocess.run(["sh", "-n", str(script)], check=True)

        with tempfile.TemporaryDirectory(prefix="lowlat-hp-") as tmp:
            root = Path(tmp)
            init_dir = root / "etc/init.d"
            tmp_dir = root / "tmp"
            init_dir.mkdir(parents=True)
            tmp_dir.mkdir(parents=True)
            call_log = root / "lowlat.log"
            mock_init = init_dir / "g100s-lowlat"
            mock_init.write_text(
                f'#!/bin/sh\n[ "$1" = "enabled" ] && exit "${{LOWLAT_ENABLED:-0}}"\n'
                f'printf "%s\\n" "$*" >> "{call_log}"\n',
                encoding="utf-8",
            )
            mock_init.chmod(0o755)

            # Run background retry block synchronously with 0s sleeps for deterministic testing
            src = HOTPLUG_IEEE80211.read_text(encoding="utf-8")
            src = src.replace("/etc/init.d/g100s-lowlat", str(mock_init))
            src = src.replace("/tmp/", str(tmp_dir) + "/")
            src = src.replace("sleep 3", "sleep 0").replace("sleep 10", "sleep 0").replace("sleep 4", "sleep 0")
            src = src.replace(") >/dev/null 2>&1 &", ") >/dev/null 2>&1")
            hp = root / "99-g100s-lowlat"
            hp.write_text(src, encoding="utf-8")
            hp.chmod(0o755)

            # Enabled + add -> runs immediate reload + 2 delayed retry passes
            subprocess.run(
                ["sh", str(hp)],
                env=dict(os.environ, ACTION="add", LOWLAT_ENABLED="0"),
                check=True,
                timeout=5,
            )
            self.assertEqual(call_log.read_text(encoding="utf-8").splitlines(), ["reload", "reload", "reload"])

            # Disabled -> does not reload
            call_log.write_text("", encoding="utf-8")
            subprocess.run(
                ["sh", str(hp)],
                env=dict(os.environ, ACTION="add", LOWLAT_ENABLED="1"),
                check=True,
                timeout=5,
            )
            self.assertEqual(call_log.read_text(encoding="utf-8"), "")

            # Action=remove -> ignored
            subprocess.run(
                ["sh", str(hp)],
                env=dict(os.environ, ACTION="remove", LOWLAT_ENABLED="0"),
                check=True,
                timeout=5,
            )
            self.assertEqual(call_log.read_text(encoding="utf-8"), "")


if __name__ == "__main__":
    unittest.main()
