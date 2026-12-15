# SPDX-License-Identifier: GPL-2.0-only
"""Compile the real v4 layout, ZRAM parser and json-c sidecar consumers offline."""
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
C = ROOT / 'package/zte/zte-pon-tools'
R = ROOT / 'package/zte/zte-rs/crates'


class HomeStatistics(unittest.TestCase):
    def test_layout_every_offset(self):
        header = (C / 'src/zte_pon_shm.h').read_text()
        rust = (R / 'zte-sys/src/uapi_shm.rs').read_text()
        c = re.findall(r'SHM_OFFSET\((\w+), (\w+), (\d+)\);', header)
        rs = re.findall(r'offset_of!\((\w+), (\w+)\) == (\d+)', rust)
        self.assertEqual(len(c), 225)
        self.assertEqual(c, rs)
        self.assertIn(('zte_pon_shm', 'last_viewer_ms', '24'), c)
        self.assertIn(('zte_pon_shm', 'l2br_slots', '2728'), c)
        self.assertIn('size_of::<zte_pon_shm>() == 3224', rust)
        subprocess.run(['clang', '-std=c11', '-Wall', '-Werror', '-I', C / 'src', '-fsyntax-only',
                        '-x', 'c', '-'], input='#include "zte_pon_shm.h"\n', text=True, check=True)

    def test_zram(self):
        source = r"""
#include "zram_stats.h"
#include <assert.h>
int main(void) {
    struct zram_stats z;
    assert(zram_parse("1048576 200000 245760 0 888888 2 3 4 5", &z));
    assert(z.original == 1048576 && z.compressed == 200000 && z.physical == 245760 && z.peak == 888888);
    assert(zram_parse("0 0 0 0 0", &z) && !z.physical);
    assert(!zram_parse("0 0 -1 0 1", &z));
    assert(!zram_parse("0 0 27bad 0 1", &z));
    assert(!zram_parse("0 0 17", &z));
    assert(!zram_parse("0 0 18446744073709551616 0 7", &z));
}
"""
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / 'zram'
            subprocess.run(['cc', '-std=c11', '-I', C / 'rpcd', '-x', 'c', '-', '-o', exe],
                           input=source, text=True, check=True)
            subprocess.run([exe], check=True)

    def test_json_snapshot_boundaries(self):
        if not shutil.which('pkg-config') or subprocess.run(['pkg-config', '--exists', 'json-c']).returncode:
            self.skipTest('json-c development headers required for host cache test')
        flags = shlex.split(subprocess.check_output(['pkg-config', '--cflags', '--libs', 'json-c'], text=True))
        common = (C / 'rpcd/home_common.inc').read_text()
        cache = (C / 'rpcd/home_cache.inc').read_text()
        # Use the actual json-c parser, size/lease and count validation. Only the
        # libubox sink and the file name change; no ubus server or live state.
        source = r"""
#define _GNU_SOURCE
#include <stdint.h>
#include <stdio.h>
#include <stdbool.h>
#include <fcntl.h>
#include <errno.h>
#include <string.h>
#include <unistd.h>
#include <json-c/json.h>
static char g_home_scratch[16384 + 2];
#define blobmsg_add_u32(b,k,v) printf("%s=%u ", k, (unsigned)(v))
#define blobmsg_add_double(b,k,v) printf("%s=%.2f ", k, (double)(v))
#define rpc_add_null(b,k) printf("%s=null ", k)
""" + common[common.index('static ssize_t rpc_read_file_raw'):common.index('static bool rpc_read_line')]
        source += cache[cache.index('static struct json_object *rpc_local_json'):
                        cache.index('static void rpc_emit_apps')].replace('/var/run/zte-home-stats.v1.json', 'sample')
        source += cache[cache.index('static bool rpc_count'):cache.index('static void rpc_copy_value')]
        source += """
int main(void) {
    struct json_object *stats = rpc_load_stats(20000);
    rpc_emit_conntrack(stats);
    if (stats) json_object_put(stats);
    return 0;
}
"""
        body = ('{"schema":1,"sample_mono_ms":5000,"conntrack":'
                '{"total":32768,"hw":8192,"sw":8192,"normal":16384,"complete":true}}')
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / 'cache'
            subprocess.run(['cc', '-std=gnu11', '-x', 'c', '-', '-o', exe, *flags],
                           input=source, text=True, check=True)
            def read(raw):
                (Path(tmp) / 'sample').write_text(raw)
                return dict(kv.split('=') for kv in subprocess.check_output([exe], cwd=tmp, text=True).split())
            self.assertEqual(read(body.ljust(16384))['hw_flow_pct'], '25.00')
            self.assertEqual(read(body)['conntrack_sw'], '8192')
            for bad in (body.ljust(16385), body + 'x', body + '\0', body[:-2],
                        body.replace('5000', '4999'), body.replace('5000', '20001'),
                        body.replace('true', 'false'), body.replace('8192', '-1'),
                        body.replace('32768', '32769'), body.replace('8192', '"8192"')):
                with self.subTest(length=len(bad)):
                    self.assertTrue(all(v == 'null' for v in read(bad).values()))
            empty = body.replace('32768', '0').replace('8192', '0').replace('16384', '0')
            self.assertEqual(read(empty)['hw_flow_pct'], 'null')
            self.assertEqual(read(empty)['conntrack_total'], '0')

    def test_viewer_only_worker(self):
        path = R / 'zte-pon-core/src/pon_shm'
        engine = (path / 'engine.rs').read_text()
        self.assertNotIn('zx279133-flows-', engine)
        self.assertNotIn('/proc/net/nf_conntrack', engine)
        slow = (path / 'home.rs').read_text()
        self.assertLess(slow.index('if !viewer_alive(viewer, now)'), slow.index('.spawn('))
        self.assertLess(slow.index('if !active()'), slow.index('"/proc/net/nf_conntrack"'))
        self.assertLess(slow.index('is_finished()'), slow.index('.join()'))
        self.assertIn('reader.viewer_ms()', slow)
        self.assertIn('!active() || file.write_all', slow)
        self.assertIn('fs::rename(&tmp, &target)', slow)
        app = (R / 'zte-sqm-ctl/src/home_snapshot.rs').read_text()
        self.assertIn('if !active() || io.ctl_call', app)
        self.assertIn('LOCK_SH | LOCK_NB', app)
        self.assertNotRegex(app, r'Command::|\\.spawn\(|\\.output\(')
