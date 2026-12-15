# SPDX-License-Identifier: GPL-2.0-only
"""Exercise the existing CPU service's configuration path against private policy files."""
from pathlib import Path
import subprocess
import tempfile
import unittest

SERVICE = Path(__file__).resolve().parents[2] / "tools/g100s-17n3/cpufreq.init"


class CpuPolicy(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.prefix = Path(tmp.name)
        self.policy = self.prefix / "policy0"
        self.policy.mkdir()
        for key, val in (("available_governors", "performance schedutil userspace"),
                         ("available_frequencies",
                          "500000 688128 900000 1000000 1100000 1200000 1300000 1400000 1500000"),
                         ("governor", "schedutil"), ("max_freq", "1000000"),
                         ("min_freq", "500000"), ("setspeed", "500000")):
            (self.policy / ("scaling_" + key)).write_text(val + "\n")

    def invoke(self, governor="performance", maximum="900000", speed="", minimum=""):
        code = SERVICE.read_text().replace("/sys/devices/system/cpu/cpufreq/", "./")
        code += """
config_load() { [ "$1" = cpufreq ]; }
config_foreach() { "$1" example; }
config_get() {
    case "$3" in
      governor) governor="$GOV";;
      minfreq) minfreq="$MIN";;
      maxfreq) maxfreq="$MAX";;
      speed) speed="$SPEED";;
      *) return 1;;
    esac
}
start
"""
        return subprocess.run(
            ["sh", "-c", code], cwd=self.prefix,
            env=dict(GOV=governor, MIN=minimum, MAX=maximum, SPEED=speed, PATH="/usr/bin:/bin"),
        )

    def read(self, key):
        return (self.policy / ("scaling_" + key)).read_text().strip()

    def test_real_start_and_reload(self):
        self.assertEqual(self.invoke().returncode, 0)
        self.assertEqual((self.read("governor"), self.read("max_freq")), ("performance", "900000"))
        self.assertEqual(self.invoke("schedutil", "1200000", "", "688128").returncode, 0)
        self.assertEqual(
            (self.read("governor"), self.read("min_freq"), self.read("max_freq")),
            ("schedutil", "688128", "1200000"),
        )
        # Lower both min and max back down cleanly
        self.assertEqual(self.invoke("schedutil", "1000000", "", "500000").returncode, 0)
        self.assertEqual(
            (self.read("governor"), self.read("min_freq"), self.read("max_freq")),
            ("schedutil", "500000", "1000000"),
        )
        self.assertEqual(self.invoke("userspace", "", "688128").returncode, 0)
        self.assertEqual((self.read("governor"), self.read("setspeed")), ("userspace", "688128"))

    def test_readback_only_accepts_the_active_thermal_ceiling(self):
        code = SERVICE.read_text().replace("/sys/class/thermal/", "./")
        cdev = self.prefix / "cooling_device7"
        cdev.mkdir()
        (cdev / "type").write_text("cpufreq-cpu0")
        (cdev / "max_state").write_text("5")
        def verify(state, actual, desired="1200000"):
            (cdev / "cur_state").write_text(str(state))
            (self.policy / "scaling_max_freq").write_text(str(actual))
            result = subprocess.run(
                ["sh", "-c", code + '\nverify_freq ./policy0/scaling_max_freq "$1"', "sh", desired],
                cwd=self.prefix, capture_output=True)
            return result.returncode
        for state, freq in ((1, 1100000), (3, 900000), (4, 688128), (5, 500000)):
            self.assertEqual(verify(state, freq), 0)
        for state, freq in ((0, 900000), (2, 1000000), (3, 500000), (5, 900000)):
            self.assertNotEqual(verify(state, freq), 0)
        self.assertNotEqual(verify(3, 900000, "688128"), 0)
        (cdev / "type").write_text("fan")
        self.assertNotEqual(verify(3, 900000), 0)

    def test_invalid_values_do_not_apply(self):
        for gov, mn, mx in (
            ("absent", "", "900000"),
            ("performance", "", "1300000"),
            ("performance", "", "1400000"),
            ("performance", "", "1500000"),
            ("performance", "", "400000"),
            ("performance", "", "780000"),
            ("performance", "", "900000x"),
            ("bad governor", "", "500000"),
            ("schedutil", "1100000", "1000000"),
            ("schedutil", "780000", "1000000"),
            ("schedutil", "1300000", "1300000"),
        ):
            self.assertNotEqual(self.invoke(gov, mx, "", mn).returncode, 0)
            self.assertEqual(
                (self.read("governor"), self.read("min_freq"), self.read("max_freq")),
                ("schedutil", "500000", "1000000"),
            )
        self.assertNotEqual(self.invoke("userspace", "900000", "750000").returncode, 0)
        self.assertEqual(self.read("governor"), "schedutil")


if __name__ == "__main__":
    unittest.main()
