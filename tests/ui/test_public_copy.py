# SPDX-License-Identifier: GPL-2.0-only
"""Check visible text, not protocol keys, fixture values or comments."""
from pathlib import Path
import re
import unittest


REPO = Path(__file__).resolve().parents[2]
ZTE = REPO / "package/zte"
PRIVATE = re.compile(r"(?<![A-Za-z0-9])(?:769|770|771|772|773|PD0|D-13|woe-hw-d16|idm-direct-d15|PPU PC 607|PPU / ZCAM|ZCAM 活跃表项)(?![A-Za-z0-9])", re.I)


def public_lines():
    for app in ZTE.glob("luci-app-zte-*"):
        for pattern in ("htdocs/**/*.js", "root/usr/share/luci/menu.d/*.json", "po/zh_Hans/*.po",
                        "root/usr/sbin/*", "root/etc/init.d/*"):
            for path in app.glob(pattern):
                if not path.is_file():
                    continue
                for lineno, raw in enumerate(path.read_text().splitlines(), 1):
                    text = raw.strip()
                    if not text or text.startswith(("//", "/*", "*", "#")):
                        continue
                    if path.suffix == ".po" and not text.startswith(("msgstr", '"')):
                        continue
                    if not path.suffix and not re.search(r"\b(?:logger|echo|printf|die|warn|log)\b", text):
                        continue
                    yield path, lineno, text
    for path in (ZTE / "zte-rs/crates/zte-pon-omci/src/ponctl", ZTE / "zte-rs/crates/zte-pon-mgr/src", ZTE / "zte-rs/crates/zte-ota/src"):
        for source in path.rglob("*.rs"):
            for lineno, raw in enumerate(source.read_text().splitlines(), 1):
                if re.search(r'"\s*(?:Created|Unbound)|\b(?:println!|push_str|log|logger|kv_str\("(?:message|error)")', raw):
                    yield source, lineno, raw

    for patch in (REPO / "target/linux/zte/patches-7.3").glob("77[123]-*.patch"):
        for n, line in enumerate(patch.read_text().splitlines(), 1):
            if line.startswith("+") and not line.startswith("+++"):
                for literal in re.findall(r'"([^"]+)"', line):
                    yield patch, n, literal


class PublicCopy(unittest.TestCase):
    def test_no_internal_labels_in_user_messages(self):
        bad = [f"{path.relative_to(REPO)}:{n}" for path, n, text in public_lines() if PRIVATE.search(text)]
        self.assertEqual(bad, [])

    def test_removed_quickstart_hooks_and_no_proxy_to_a_missing_socket(self):
        for app in ZTE.glob("luci-app-zte-*"):
            for path in app.rglob("*"):
                if path.is_file() and path.suffix in {".lua", ".js", ".css", ".json"}:
                    self.assertNotIn("quickstart", path.read_text().lower(), str(path))
        for board in ("g100s-17n3", "g100p-17n3-256m"):
            cfg = (REPO / f"configs/{board}-istoreos-25.12.defconfig").read_text()
            self.assertIn("CONFIG_PACKAGE_luci-app-store=y", cfg)
            self.assertNotRegex(cfg, r"(?m)^CONFIG_PACKAGE_(?:luci-app-)?quickstart=[ym]$")

    def test_no_argon_conflicting_header_elements(self):
        pat = re.compile(r"\b(?:E|el)\(\s*['\"]header['\"]")
        bad = []
        for app in ZTE.glob("luci-app-zte-*"):
            for path in app.glob("htdocs/**/*.js"):
                if not path.is_file():
                    continue
                for lineno, line in enumerate(path.read_text().splitlines(), 1):
                    if pat.search(line):
                        bad.append(f"{path.relative_to(REPO)}:{lineno}")
        self.assertEqual(bad, [], f"Argon theme styles <header> globally; use <div> instead: {bad}")
