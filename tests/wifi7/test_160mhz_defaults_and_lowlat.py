#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Always-on host unit tests for EHT160 background_radar safety guard, G100S/G100P 5G lowlat migration, and P2-1 (mt76-tx CPU1 pin)."""
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
WIFI_MESH_96 = ROOT / "target/linux/zte/zx279133/base-files/etc/uci-defaults/96-g100s-wifi-mesh"
LOWLAT_INIT = ROOT / "target/linux/zte/zx279133/base-files/etc/init.d/g100s-lowlat"
HOTPLUG_FW4 = ROOT / "target/linux/zte/zx279133/base-files/etc/hotplug.d/net/99-zte-wifi-fw4"
HOTPLUG_IEEE80211 = ROOT / "target/linux/zte/zx279133/base-files/etc/hotplug.d/ieee80211/99-g100s-lowlat"

EXPECTED_RADIO1_MU_EDCA = {
    "wireless.radio1.he_mu_edca_ac_vo_aifsn": "2",
    "wireless.radio1.he_mu_edca_ac_vo_ecwmin": "3",
    "wireless.radio1.he_mu_edca_ac_vo_ecwmax": "4",
    "wireless.radio1.he_mu_edca_ac_vo_timer": "4",
    "wireless.radio1.he_mu_edca_ac_vi_aifsn": "3",
    "wireless.radio1.he_mu_edca_ac_vi_ecwmin": "4",
    "wireless.radio1.he_mu_edca_ac_vi_ecwmax": "5",
    "wireless.radio1.he_mu_edca_ac_vi_timer": "4",
    "wireless.radio1.he_mu_edca_ac_be_aifsn": "6",
    "wireless.radio1.he_mu_edca_ac_be_ecwmin": "5",
    "wireless.radio1.he_mu_edca_ac_be_ecwmax": "7",
    "wireless.radio1.he_mu_edca_ac_be_timer": "8",
    "wireless.radio1.he_mu_edca_ac_bk_aifsn": "15",
    "wireless.radio1.he_mu_edca_ac_bk_ecwmin": "6",
    "wireless.radio1.he_mu_edca_ac_bk_ecwmax": "9",
    "wireless.radio1.he_mu_edca_ac_bk_timer": "8",
}
EXPECTED_IFACE1_LOWLAT = {
    "wireless.default_radio1.dtim_period": "1",
    "wireless.default_radio1.uapsd": "0",
}


class Wifi160DefaultsAndLowlatTests(unittest.TestCase):
    def make_96_mesh_env(
        self,
        wireless_kv: dict,
        modes: str = "EHT160",
        board: str = "g100s-17n3",
        staged: bool = False,
    ):
        tmp = tempfile.TemporaryDirectory(prefix="mesh96-")
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        for sub in ("etc/config", "proc/device-tree", "tmp/.uci", "bin"):
            (root / sub).mkdir(parents=True, exist_ok=True)
        (root / "proc/device-tree/compatible").write_bytes(
            f"zte,{board}\0zte,zx279133\0".encode("utf-8")
        )
        (root / "etc/config/wireless").write_text("config wifi-device 'radio0'\n", encoding="utf-8")
        if staged:
            (root / "tmp/.uci/wireless").write_text("pending\n", encoding="utf-8")
        (root / "etc/board.json").write_text("{}\n", encoding="utf-8")
        (root / "phy").write_text("test/phy\n", encoding="utf-8")
        (root / "modes").write_text(modes + "\n", encoding="utf-8")

        state = root / "uci_state.txt"
        commit_log = root / "uci_commits.log"
        commit_log.write_text("", encoding="utf-8")

        def write_state(kv: dict):
            state.write_text("".join(f"{k}={v}\n" for k, v in kv.items()), encoding="utf-8")

        def read_state() -> dict:
            out = {}
            for line in state.read_text(encoding="utf-8").splitlines():
                if "=" in line:
                    k, v = line.split("=", 1)
                    out[k] = v
            return out

        write_state(wireless_kv)

        uci_bin = root / "bin/uci"
        uci_bin.write_text(
            f"""#!/bin/sh
[ "$1" = "-q" ] && shift
STATE="{state}"
CLOG="{commit_log}"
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
        printf '%s\\n' "$2" >> "$CLOG"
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

        def run_once():
            subprocess.run(["sh", "-c", script], cwd=root, env=env, check=True, timeout=8)
            return read_state()

        return run_once, read_state, write_state, commit_log

    def run_96_mesh(self, wireless_kv: dict, modes: str = "EHT160", board: str = "g100s-17n3"):
        run_once, _, _, _ = self.make_96_mesh_env(wireless_kv, modes=modes, board=board)
        return run_once()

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

    def test_96_mesh_mode_0755_and_sh_syntax(self):
        self.assertEqual(stat.S_IMODE(WIFI_MESH_96.stat().st_mode), 0o755)
        subprocess.run(["sh", "-n", str(WIFI_MESH_96)], check=True)

    def test_fresh_install_applies_5g_lowlat_defaults_on_both_g100_boards(self):
        for board in ("g100s-17n3", "g100p-17n3-256m"):
            out = self.run_96_mesh(self.factory_wireless(), board=board)
            self.assertEqual(out.get("wireless.radio1.htmode"), "EHT160", board)
            self.assertEqual(out.get("wireless.radio1.country"), "CN", board)
            self.assertEqual(out.get("wireless.radio0.country"), "CN", board)
            self.assertNotIn("wireless.radio1.background_radar", out)
            self.assertNotIn("wireless.radio0.background_radar", out)
            self.assertEqual(out.get("system.@system[0].g100s_wifi_mesh_init"), "1", board)
            self.assertEqual(out.get("system.@system[0].g100s_wifi_lowlat_v212"), "1", board)

            for key, expected in {**EXPECTED_RADIO1_MU_EDCA, **EXPECTED_IFACE1_LOWLAT}.items():
                self.assertEqual(out.get(key), expected, f"{board}: {key}")

            # 2.4 GHz radio0 / default_radio0 must not receive 5 GHz lowlat overrides
            for k in out:
                self.assertFalse(k.startswith("wireless.radio0.he_mu_edca_"), f"unexpected {k}")
            self.assertNotIn("wireless.default_radio0.dtim_period", out)
            self.assertNotIn("wireless.default_radio0.uapsd", out)

            # Verify strict VO < VI < BE < BK monotonicity on applied values
            for field in ("aifsn", "ecwmin", "ecwmax"):
                vals = [int(out[f"wireless.radio1.he_mu_edca_ac_{ac}_{field}"]) for ac in ("vo", "vi", "be", "bk")]
                self.assertTrue(vals[0] < vals[1] < vals[2] < vals[3], f"{board} {field}: {vals}")
            timers = [int(out[f"wireless.radio1.he_mu_edca_ac_{ac}_timer"]) for ac in ("vo", "vi", "be", "bk")]
            self.assertTrue(timers[0] <= timers[1] <= timers[2] <= timers[3], f"{board} timer: {timers}")

    def test_sysupgrade_fills_missing_lowlat_defaults_preserving_user_overrides(self):
        # Simulate config-preserving sysupgrade where g100s_wifi_mesh_init is already set
        # and user customized SSID, key, channel, htmode, txpower, and partial lowlat options.
        kv = self.factory_wireless()
        kv.update(
            {
                "system.@system[0].g100s_wifi_mesh_init": "1",
                "wireless.radio1.country": "US",
                "wireless.radio1.htmode": "EHT80",
                "wireless.radio1.txpower": "20",
                "wireless.default_radio1.ssid": "MyHome5G",
                "wireless.default_radio1.disabled": "0",
                "wireless.default_radio1.dtim_period": "3",
                "wireless.default_radio1.uapsd": "1",
                "wireless.radio1.he_mu_edca_ac_vo_timer": "16",
                "wireless.radio1.he_mu_edca_ac_be_aifsn": "8",
            }
        )
        out = self.run_96_mesh(kv)

        # User values must never be overwritten
        self.assertEqual(out["wireless.radio1.country"], "US")
        self.assertEqual(out["wireless.radio1.htmode"], "EHT80")
        self.assertEqual(out["wireless.radio1.txpower"], "20")
        self.assertEqual(out["wireless.default_radio1.ssid"], "MyHome5G")
        self.assertEqual(out["wireless.default_radio1.disabled"], "0")
        self.assertEqual(out["wireless.default_radio1.dtim_period"], "3")
        self.assertEqual(out["wireless.default_radio1.uapsd"], "1")
        self.assertEqual(out["wireless.radio1.he_mu_edca_ac_vo_timer"], "16")
        self.assertEqual(out["wireless.radio1.he_mu_edca_ac_be_aifsn"], "8")
        self.assertNotIn("wireless.radio1.background_radar", out)
        self.assertEqual(out.get("system.@system[0].g100s_wifi_lowlat_v212"), "1")

        # Only unset HE MU-EDCA keys were populated
        for key, expected in EXPECTED_RADIO1_MU_EDCA.items():
            if key in ("wireless.radio1.he_mu_edca_ac_vo_timer", "wireless.radio1.he_mu_edca_ac_be_aifsn"):
                continue
            self.assertEqual(out.get(key), expected, key)

        # Canonical uapsd_advertisement_enabled='1' alias is also respected without injecting uapsd='0'
        kv_alias = self.factory_wireless()
        kv_alias.update(
            {
                "system.@system[0].g100s_wifi_mesh_init": "1",
                "wireless.default_radio1.uapsd_advertisement_enabled": "1",
            }
        )
        out_alias = self.run_96_mesh(kv_alias)
        self.assertEqual(out_alias.get("wireless.default_radio1.uapsd_advertisement_enabled"), "1")
        self.assertNotIn("wireless.default_radio1.uapsd", out_alias)
        self.assertEqual(out_alias.get("wireless.default_radio1.dtim_period"), "1")

    def test_second_run_is_strictly_idempotent_with_no_wireless_commit(self):
        run_once, _, write_state, commit_log = self.make_96_mesh_env(self.factory_wireless())
        first = run_once()
        self.assertEqual(first.get("system.@system[0].g100s_wifi_lowlat_v212"), "1")
        self.assertEqual(first.get("wireless.default_radio1.dtim_period"), "1")

        # User later deletes/edits lowlat options and reverts htmode
        mutated = dict(first)
        mutated.pop("wireless.default_radio1.dtim_period")
        mutated.pop("wireless.radio1.he_mu_edca_ac_be_timer")
        mutated["wireless.default_radio1.uapsd"] = "1"
        mutated["wireless.radio1.htmode"] = "EHT80"
        write_state(mutated)
        commit_log.write_text("", encoding="utf-8")

        second = run_once()
        self.assertEqual(second, mutated)
        self.assertEqual(commit_log.read_text(encoding="utf-8").splitlines(), [])

    def test_lowlat_migration_guards_board_staged_band_and_iface_mode(self):
        # 1. Non-G100 board leaves everything untouched
        base = self.factory_wireless()
        out_other = self.run_96_mesh(base, board="other-board")
        self.assertEqual(out_other, base)

        # 2. Staged uncommitted /tmp/.uci/wireless skips migration and does not set sentinel
        run_staged, _, _, clog = self.make_96_mesh_env(
            {**base, "system.@system[0].g100s_wifi_mesh_init": "1"},
            staged=True,
        )
        out_staged = run_staged()
        self.assertNotIn("system.@system[0].g100s_wifi_lowlat_v212", out_staged)
        self.assertNotIn("wireless.default_radio1.dtim_period", out_staged)
        self.assertEqual(clog.read_text(encoding="utf-8").splitlines(), [])

        # 3. radio1 with non-5g band is never touched
        kv_2g = {**base, "system.@system[0].g100s_wifi_mesh_init": "1", "wireless.radio1.band": "2g"}
        out_2g = self.run_96_mesh(kv_2g)
        self.assertNotIn("wireless.radio1.he_mu_edca_ac_vo_aifsn", out_2g)
        self.assertNotIn("wireless.default_radio1.dtim_period", out_2g)
        self.assertEqual(out_2g.get("system.@system[0].g100s_wifi_lowlat_v212"), "1")

        # 4. default_radio1 in sta mode skips AP-only dtim_period/uapsd, still tunes radio1 MU-EDCA
        kv_sta = {**base, "system.@system[0].g100s_wifi_mesh_init": "1", "wireless.default_radio1.mode": "sta"}
        out_sta = self.run_96_mesh(kv_sta)
        self.assertEqual(out_sta.get("wireless.radio1.he_mu_edca_ac_vo_aifsn"), "2")
        self.assertNotIn("wireless.default_radio1.dtim_period", out_sta)
        self.assertNotIn("wireless.default_radio1.uapsd", out_sta)
        self.assertEqual(out_sta.get("system.@system[0].g100s_wifi_lowlat_v212"), "1")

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
