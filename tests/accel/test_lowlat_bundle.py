#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Offline verification for v1.4.4 gaming low-latency isolation & AQL bundle."""
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
CPUPIN_C = ROOT / "package/zte/zte-core/src/cpupin.c"
ZTE_CORE_SRC = ROOT / "package/zte/zte-core/src"
ZTE_CORE_MK = ROOT / "package/zte/zte-core/Makefile"
LOWLAT_INIT = ROOT / "target/linux/zte/zx279133/base-files/etc/init.d/g100s-lowlat"
HOTPLUG_FW4 = ROOT / "target/linux/zte/zx279133/base-files/etc/hotplug.d/net/99-zte-wifi-fw4"
HOTPLUG_IEEE80211 = ROOT / "target/linux/zte/zx279133/base-files/etc/hotplug.d/ieee80211/99-g100s-lowlat"
DEFAULTS_95 = ROOT / "target/linux/zte/zx279133/base-files/etc/uci-defaults/95-g100s-17n3-defaults"
CPUPIN_RS = ROOT / "package/zte/zte-rs/crates/zte-npu-ctl/src/cpupin.rs"
PATCH_428 = ROOT / "target/linux/zte/patches-7.3/428-net-zx279133-wifi-woe-offload.patch"


def _mk_proc(proc_root: Path, pid: int, comm: str, cmdline: bytes, tids):
    pdir = proc_root / str(pid)
    (pdir / "task").mkdir(parents=True, exist_ok=True)
    (pdir / "comm").write_text(comm + "\n", encoding="utf-8")
    (pdir / "cmdline").write_bytes(cmdline)
    for tid in tids:
        (pdir / "task" / str(tid)).mkdir(exist_ok=True)


class LowlatBundleTest(unittest.TestCase):
    def test_cpupin_compile_and_proc_matching(self):
        cc = shutil.which("cc") or shutil.which("gcc") or shutil.which("clang")
        self.assertIsNotNone(cc, "Need host C compiler for cpupin.c unit test")

        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            harness = tmp_path / "harness.c"
            binary = tmp_path / "test_cpupin"
            harness.write_text(
                '#include "zte_core.h"\n'
                'int main(int argc, char **argv) { return zte_cpupin_main(argc, argv); }\n',
                encoding="utf-8",
            )
            subprocess.run(
                [
                    cc,
                    "-std=c11",
                    "-D_GNU_SOURCE",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    f"-I{ZTE_CORE_SRC}",
                    str(CPUPIN_C),
                    str(harness),
                    "-o",
                    str(binary),
                ],
                check=True,
            )

            proc = tmp_path / "proc"
            proc.mkdir()
            _mk_proc(proc, 101, "uhttpd", b"/usr/sbin/uhttpd\0-f\0", [101])
            _mk_proc(proc, 201, "odhcpd", b"/usr/sbin/odhcpd\0", [201, 202, 203, 204])
            # Linux truncates /proc/<pid>/comm to 15 chars ("sqm-npu-autorat")
            _mk_proc(
                proc,
                301,
                "sqm-npu-autorat",
                b"/usr/sbin/sqm-npu-autorate\0--daemon\0",
                [301, 302],
            )
            _mk_proc(proc, 401, "zte-pond", b"/usr/sbin/zte-pond\0", [401, 402])
            _mk_proc(proc, 501, "hostapd", b"/usr/sbin/hostapd\0-s\0", [501])
            _mk_proc(proc, 601, "ksoftirqd/1", b"", [601])

            # 1) Match by full cmdline argv[0] basename ("sqm-npu-autorate") + comm
            res = subprocess.run(
                [
                    str(binary),
                    "--proc-root",
                    str(proc),
                    "--cpu",
                    "0",
                    "--nice",
                    "5",
                    "--comm",
                    "uhttpd,odhcpd,sqm-npu-autorate,zte-pond",
                    "--dry-run",
                    "--verbose",
                ],
                check=True,
                capture_output=True,
                text=True,
            )
            lines = res.stdout.splitlines()
            matches = [ln for ln in lines if ln.startswith("match ")]
            self.assertEqual(len(matches), 9, f"Expected 9 matched tids, got: {matches}")
            self.assertIn("match pid=101 tid=101 name=uhttpd cpu=0 nice=5", matches)
            for tid in (201, 202, 203, 204):
                self.assertIn(f"match pid=201 tid={tid} name=odhcpd cpu=0 nice=5", matches)
            for tid in (301, 302):
                self.assertIn(f"match pid=301 tid={tid} name=sqm-npu-autorate cpu=0 nice=5", matches)
            for tid in (401, 402):
                self.assertIn(f"match pid=401 tid={tid} name=zte-pond cpu=0 nice=5", matches)
            self.assertFalse(any("hostapd" in m or "ksoftirqd" in m for m in matches))
            self.assertIn("cpupin: procs=4 tids=9 cpu=0 nice=5", lines[-1])

            # 2) Restore mode: --cpu all --nice 0
            res_all = subprocess.run(
                [
                    str(binary),
                    "--proc-root",
                    str(proc),
                    "--cpu",
                    "all",
                    "--nice",
                    "0",
                    "--comm",
                    "sqm-npu-autorat",
                    "--dry-run",
                    "--verbose",
                ],
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertIn("match pid=301 tid=301 name=sqm-npu-autorat cpu=all nice=0", res_all.stdout)
            self.assertIn("match pid=301 tid=302 name=sqm-npu-autorat cpu=all nice=0", res_all.stdout)
            self.assertIn("cpupin: procs=1 tids=2 cpu=all nice=0", res_all.stdout)

            # 3) Argument validation rejects bad inputs cleanly
            for bad_args in (
                ["--cpu", "0"],
                ["--comm", "uhttpd", "--cpu", "-1"],
                ["--comm", "uhttpd", "--cpu", "abc"],
                ["--comm", "uhttpd", "--nice", "20"],
                ["--comm", "uhttpd", "--nice", "-21"],
                ["--comm", "uhttpd,"],
                ["--unknown"],
            ):
                bad = subprocess.run([str(binary), *bad_args], capture_output=True, text=True)
                self.assertEqual(bad.returncode, 2, f"Expected rc=2 for {bad_args}, got {bad.returncode}")

    def test_scripts_syntax_and_permissions(self):
        for script in (LOWLAT_INIT, HOTPLUG_FW4, HOTPLUG_IEEE80211, DEFAULTS_95):
            self.assertTrue(script.is_file(), f"Missing script: {script}")
            mode = stat.S_IMODE(script.stat().st_mode)
            self.assertEqual(mode, 0o755, f"Expected 0755 on {script}, got {oct(mode)}")
            subprocess.run(["sh", "-n", str(script)], check=True)

    def test_lowlat_aql_apply_and_restore(self):
        text = LOWLAT_INIT.read_text(encoding="utf-8")
        # Extract the pure-POSIX helper functions (skip rc.common shebang)
        for expected in (
            "printf '0 2000 5000\\n'",
            "printf '1 2000 6000\\n'",
            "printf '2 2000 5000\\n'",
            "printf '3 1500 3000\\n'",
            "printf '12000\\n'",
            "printf '0 5000 12000\\n'",
            "printf '3 5000 12000\\n'",
            "printf '24000\\n'",
        ):
            self.assertIn(expected, text)

        with tempfile.TemporaryDirectory() as tmp:
            phy0 = Path(tmp) / "phy0"
            phy0.mkdir()
            lim = phy0 / "aql_txq_limit"
            thr = phy0 / "aql_threshold"
            lim.write_text("", encoding="utf-8")
            thr.write_text("", encoding="utf-8")

            # Source script functions and invoke lowlat_apply_aql in both modes
            runner = (
                f'LOWLAT_AQL_ROOT="{tmp}"\n'
                f'. "{LOWLAT_INIT}"\n'
                'lowlat_apply_aql lowlat\n'
            )
            subprocess.run(["sh", "-c", runner], check=True)
            self.assertEqual(thr.read_text(encoding="utf-8").strip(), "12000")
            # Last write to a regular file is AC_BK (3 1500 3000)
            self.assertEqual(lim.read_text(encoding="utf-8").strip(), "3 1500 3000")

            restore = (
                f'LOWLAT_AQL_ROOT="{tmp}"\n'
                f'. "{LOWLAT_INIT}"\n'
                'lowlat_apply_aql default\n'
            )
            subprocess.run(["sh", "-c", restore], check=True)
            self.assertEqual(thr.read_text(encoding="utf-8").strip(), "24000")
            self.assertEqual(lim.read_text(encoding="utf-8").strip(), "3 5000 12000")

    def test_hotplug_defaults_and_hardware_wmm_invariants(self):
        hotplug = HOTPLUG_FW4.read_text(encoding="utf-8")
        self.assertIn("*zx279133-pon*)", hotplug)
        self.assertIn("*mt7996e*)", hotplug)
        self.assertIn("zte_wifi_set_irq_mask \"$irq\" 1", hotplug)
        self.assertIn("/etc/init.d/g100s-lowlat enabled", hotplug)
        self.assertIn("/etc/init.d/g100s-lowlat reload", hotplug)
        # Ensure g100s-lowlat reload runs AFTER fw4 reload and has delayed re-apply
        # to defeat procd packet_steering resetting mt76-tx affinity.
        fw4_pos = hotplug.index("fw4 reload")
        post_reload_pos = hotplug.index("zte_wifi_reload_lowlat", fw4_pos)
        self.assertGreater(post_reload_pos, fw4_pos)
        self.assertIn("sleep 6", hotplug[post_reload_pos:])

        ieee_hotplug = HOTPLUG_IEEE80211.read_text(encoding="utf-8")
        self.assertIn("add|change)", ieee_hotplug)
        self.assertIn("/etc/init.d/g100s-lowlat enabled", ieee_hotplug)
        self.assertIn("/etc/init.d/g100s-lowlat reload", ieee_hotplug)

        cpupin_rs = CPUPIN_RS.read_text(encoding="utf-8")
        self.assertIn("--kthread-only", cpupin_rs)
        self.assertIn("is_proc_kthread", cpupin_rs)
        self.assertIn("strip_suffix('*')", cpupin_rs)
        self.assertIn("test_prefix_wildcard_and_kthread_only_mt76_tx", cpupin_rs)

        defaults = DEFAULTS_95.read_text(encoding="utf-8")
        self.assertIn("/etc/init.d/g100s-lowlat enable", defaults)
        self.assertIn("/etc/init.d/g100s-lowlat start", defaults)
        # Keep safe performance @ 1200 MHz fixed-rail default cap intact
        self.assertIn("cpufreq.@cpufreq[0].governor='performance'", defaults)
        self.assertIn("cpufreq.@cpufreq[0].maxfreq='1200000'", defaults)

        mk = ZTE_CORE_MK.read_text(encoding="utf-8")
        m_rel = re.search(r"^PKG_RELEASE:=(\d+)$", mk, re.M)
        self.assertIsNotNone(m_rel)
        self.assertGreaterEqual(int(m_rel.group(1)), 21)
        main_c = (ZTE_CORE_SRC / "zte_core_main.c").read_text(encoding="utf-8")
        self.assertIn('{ "cpupin",', main_c)

        # Verify PPU D-17b hardware WMM QoS remains enabled in kernel patch 428
        p428 = PATCH_428.read_text(encoding="utf-8")
        self.assertIn("wifi_wmm_qos = true;", p428)
        self.assertIn("movi r25[5:0], 0x20 (q2 -> AC_VI CS4)", p428)

    def test_lowlat_wifi_threads_prefers_zte_core_and_falls_back_to_taskset(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            proc = root / "proc"
            bin_dir = root / "bin"
            proc.mkdir()
            bin_dir.mkdir()
            (proc / "cpuinfo").write_text("processor\t: 0\nprocessor\t: 1\n", encoding="utf-8")
            _mk_proc(proc, 3794, "mt76-tx phy0", b"", [3794])
            _mk_proc(proc, 3795, "mt76-tx-user", b"/usr/bin/mt76-tx-user\0", [3795])

            zc_log = root / "zte-core.log"
            ts_log = root / "taskset.log"
            zc = bin_dir / "zte-core"
            zc.write_text(f'#!/bin/sh\nprintf "%s\\n" "$*" >> "{zc_log}"\nexit 0\n', encoding="utf-8")
            zc.chmod(0o755)
            ts = bin_dir / "taskset"
            ts.write_text(
                f'#!/bin/sh\nprintf "%s\\n" "$*" >> "{ts_log}"\n'
                'case "$2" in 0x*) exit 0;; esac\n'
                '[ "${REQUIRE_HEX:-0}" = "1" ] && exit 1\nexit 0\n',
                encoding="utf-8",
            )
            ts.chmod(0o755)
            env = dict(os.environ, PATH=f"{bin_dir}:/usr/bin:/bin")

            # 1) Primary zte-core cpupin path pins CPU1 and restores all without invoking taskset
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
            self.assertFalse(ts_log.exists())

            # 2) Older zte-core returning non-zero falls back cleanly to taskset (including 0x retry)
            zc_fail = bin_dir / "zte-core-old"
            zc_fail.write_text("#!/bin/sh\nexit 2\n", encoding="utf-8")
            zc_fail.chmod(0o755)
            env_hex = dict(env, REQUIRE_HEX="1")
            subprocess.run(
                [
                    "sh",
                    "-c",
                    f'LOWLAT_PROC_ROOT="{proc}"\nLOWLAT_ZTE_CORE="{zc_fail}"\n'
                    f'. "{LOWLAT_INIT}"\nlowlat_pin_wifi_threads 2\n',
                ],
                env=env_hex,
                check=True,
            )
            self.assertEqual(
                ts_log.read_text(encoding="utf-8").splitlines(),
                ["-p 2 3794", "-p 0x2 3794"],
            )


if __name__ == "__main__":
    unittest.main()
