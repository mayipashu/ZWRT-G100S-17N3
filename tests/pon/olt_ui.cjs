// SPDX-License-Identifier: GPL-2.0-only
// Regression tests for Mini-OLT LuCI UI, rpcd/ubus backend, ACL, init script & XSS/injection safety.
'use strict';

const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const repoRoot = path.resolve(__dirname, '../..');
const appDir = path.join(repoRoot, 'package/zte/luci-app-zte-pon');
const oltJsPath = path.join(appDir, 'htdocs/luci-static/resources/view/zte-pon/olt.js');
const apiJsPath = path.join(appDir, 'htdocs/luci-static/resources/zte-pon/api.js');
const cssPath = path.join(appDir, 'htdocs/luci-static/resources/zte-pon/zte-pon.css');
const menuPath = path.join(appDir, 'root/usr/share/luci/menu.d/luci-app-zte-pon.json');
const aclPath = path.join(appDir, 'root/usr/share/rpcd/acl.d/luci-app-zte-pon.json');
const rpcdPath = path.join(appDir, 'root/usr/libexec/rpcd/luci.zte-pon');
const initPath = path.join(appDir, 'root/etc/init.d/zwrt-olt');
const uciCfgPath = path.join(appDir, 'root/etc/config/zwrt-olt');
const makefilePath = path.join(appDir, 'Makefile');

// ── 1. Static Hygiene, Syntax, ACL, Menu & Zero-Resident Defaults ──────────

for (const p of [oltJsPath, apiJsPath, cssPath, menuPath, aclPath, rpcdPath, initPath, uciCfgPath, makefilePath]) {
	assert.equal(fs.existsSync(p), true, 'Missing expected file: ' + p);
}

execFileSync(process.execPath, ['--check', oltJsPath], { stdio: 'pipe' });
execFileSync(process.execPath, ['--check', apiJsPath], { stdio: 'pipe' });
execFileSync('/bin/sh', ['-n', rpcdPath], { stdio: 'pipe' });
execFileSync('/bin/sh', ['-n', initPath], { stdio: 'pipe' });

assert.ok((fs.statSync(rpcdPath).mode & 0o111) !== 0, 'rpcd script must be executable');
assert.ok((fs.statSync(initPath).mode & 0o111) !== 0, 'init script must be executable');

const oltSrc = fs.readFileSync(oltJsPath, 'utf8');
const cssSrc = fs.readFileSync(cssPath, 'utf8');
const menuJson = JSON.parse(fs.readFileSync(menuPath, 'utf8'));
const aclRaw = fs.readFileSync(aclPath, 'utf8');
const aclJson = JSON.parse(aclRaw)['luci-app-zte-pon'];
const uciCfgRaw = fs.readFileSync(uciCfgPath, 'utf8');
const mkRaw = fs.readFileSync(makefilePath, 'utf8');

// jsmin & Argon & XSS & zero-polling invariants
assert.equal(oltSrc.includes('`'), false, 'olt.js must avoid ES6 template literals for jsmin');
assert.equal(/\b(?:E|el)\(\s*['"]header['"]/.test(oltSrc), false, 'olt.js must never emit <header>');
assert.equal(/\.(?:inner|outer)HTML\s*=|insertAdjacentHTML|document\.write|\beval\s*\(|new\s+Function\b/.test(oltSrc), false, 'olt.js must have no unsafe HTML/eval sinks');
assert.equal(/'require\s+poll'|poll\.add\s*\(/.test(oltSrc), false, 'olt.js must not run background polling');
assert.equal(/quickstart/i.test(oltSrc), false, 'olt.js must not reference quickstart');
assert.equal((cssSrc.match(/\{/g) || []).length, (cssSrc.match(/\}/g) || []).length, 'zte-pon.css braces must be balanced');

// Menu registration
assert.deepEqual(menuJson['admin/ont/olt'], {
	title: '下联光口（Mini-OLT）',
	order: 25,
	action: { type: 'view', path: 'zte-pon/olt' },
	depends: { acl: ['luci-app-zte-pon'] }
});

// ACL strict non-wildcard boundary
assert.equal(aclRaw.includes('*'), false, 'ACL must never contain wildcard *');
assert.deepEqual(aclJson.read.ubus['luci.zte-pon'], ['olt_overview']);
assert.deepEqual(aclJson.write.ubus['luci.zte-pon'], ['olt_apply', 'olt_discover']);
assert.equal(aclJson.read.ubus['luci.zte-pon'].includes('olt_apply'), false);
assert.equal(aclJson.read.ubus['luci.zte-pon'].includes('olt_discover'), false);
assert.equal(Object.keys(aclJson.read.file || {}).some(k => /zwrt-olt/.test(k)), false, 'zwrt-olt must stay behind scoped rpcd plugin');
assert.equal(Object.keys(aclJson.write.file || {}).some(k => /zwrt-olt/.test(k)), false, 'zwrt-olt must stay behind scoped rpcd plugin');

// Default disabled UCI config & Makefile
assert.match(uciCfgRaw, /^\s*option\s+enabled\s+'0'$/m);
assert.match(uciCfgRaw, /^\s*option\s+mode\s+'gpon'$/m);
assert.match(uciCfgRaw, /^\s*option\s+policy_mode\s+'transparent'$/m);
assert.match(mkRaw, /\/etc\/config\/zwrt-olt/);
assert.doesNotMatch(mkRaw, /zwrt-olt\s+(?:enable|start)/);

// ── 2. Real Execution Tests for rpcd Plugin & Init Script ──────────────────

function makeExecutable(filePath, content) {
	fs.writeFileSync(filePath, content, { mode: 0o755 });
}

function runRpcdAndInitTests() {
	const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'zwrt-olt-rpcd-test-'));
	try {
		const binDir = path.join(tmp, 'bin');
		const sysfsDir = path.join(tmp, 'fttr0');
		const runDir = path.join(tmp, 'run');
		const uciFile = path.join(tmp, 'uci.kv');
		const logFile = path.join(tmp, 'actions.log');
		const stateFile = path.join(runDir, 'state.json');
		const runningFlag = path.join(tmp, 'is_running');

		fs.mkdirSync(binDir, { recursive: true });
		fs.mkdirSync(sysfsDir, { recursive: true });
		fs.mkdirSync(runDir, { recursive: true });

		fs.writeFileSync(uciFile, 'zwrt-olt.main.enabled=0\nzwrt-olt.main.mode=gpon\nzwrt-olt.main.policy_mode=transparent\n');
		fs.writeFileSync(path.join(sysfsDir, 'fttr_client_isolate'), '0\n');
		fs.writeFileSync(path.join(sysfsDir, 'fttr_isolate_stats'), 'enabled=0 tx_drops=4 rx_drops=2 total_drops=6\n');

		const mockUci = path.join(binDir, 'uci');
		makeExecutable(mockUci, [
			'#!/bin/sh',
			'DB="' + uciFile + '"',
			'[ "$1" = "-q" ] && shift',
			'case "$1" in',
			'get)',
			'  awk -F= -v k="$2" \'$1 == k { v = substr($0, length($1)+2) } END { if (v != "") print v }\' "$DB"',
			'  ;;',
			'set)',
			'  k="${2%%=*}"; v="${2#*=}"',
			'  grep -v "^${k}=" "$DB" > "$DB.tmp" 2>/dev/null || true',
			'  printf "%s=%s\\n" "$k" "$v" >> "$DB.tmp"',
			'  mv "$DB.tmp" "$DB"',
			'  ;;',
			'commit)',
			'  printf "uci commit %s\\n" "$2" >> "' + logFile + '"',
			'  ;;',
			'esac'
		].join('\n') + '\n');

		const mockOlt = path.join(binDir, 'zwrt-olt');
		makeExecutable(mockOlt, [
			'#!/bin/sh',
			'printf "zwrt-olt %s\\n" "$*" >> "' + logFile + '"',
			'[ -f "' + tmp + '/hw_fail" ] && { echo "未检测到 /dev/peripheral 设备" >&2; exit 1; }',
			'mode="gpon"',
			'if [ "$1" = "--mode" ]; then mode="$2"; shift 2; fi',
			'case "$1" in',
			'diag)',
			'  printf \'{"光模块型号":"UX3326S","硬件就绪":true,"gpio6已释放":false,"初始化校验通过":true,"掉电复位告警":false,"激光已开启":false,"标定已加载":true,"发射光功率dBm":null,"偏置电流mA":0.0,"供电电压V":3.31,"模块温度C":41.2,"光衰告警级别":"正常"}\\n\'',
			'  ;;',
			'status)',
			'  printf \'{"制式编码":"%s","制式名称":"GPON 2.5G/1.25G","已初始化":false,"下行激光已开启":false,"业务模式编码":"transparent","业务模式":"通用透明桥接","客户端横向隔离":false,"已拦截横向帧数":6,"已登记从光猫总数":0,"在线从光猫数":0,"当前活跃告警数":0,"光模块":{"光模块型号":"UX3326S","硬件就绪":true}}\\n\' "$mode"',
			'  ;;',
			'discover)',
			'  printf \'{"操作":"触发光猫发现","结果":"已完成","当前制式":"%s","已处理控制报文数":2,"新发现从光猫数":1,"新完成下发数":1,"当前在线从光猫数":1}\\n\' "$mode"',
			'  ;;',
			'laser-off)',
			'  printf \'{"ok":true,"action":"laser-off"}\\n\'',
			'  ;;',
			'*) exit 2 ;;',
			'esac'
		].join('\n') + '\n');

		const mockInit = path.join(binDir, 'zwrt-olt.init');
		makeExecutable(mockInit, [
			'#!/bin/sh',
			'case "$1" in',
			'running)',
			'  [ -f "' + runningFlag + '" ] && exit 0 || exit 1',
			'  ;;',
			'start|restart)',
			'  printf "init %s\\n" "$1" >> "' + logFile + '"',
			'  : > "' + runningFlag + '"',
			'  ;;',
			'stop)',
			'  printf "init stop\\n" >> "' + logFile + '"',
			'  rm -f "' + runningFlag + '"',
			'  ;;',
			'esac'
		].join('\n') + '\n');

		const rpcdEnv = Object.assign({}, process.env, {
			PATH: binDir + ':' + (process.env.PATH || '/usr/bin:/bin'),
			UCI_BIN: mockUci,
			ZWRT_OLT_BIN: mockOlt,
			ZWRT_OLT_INIT: mockInit,
			ZWRT_OLT_STATE_FILE: stateFile,
			ZWRT_OLT_SYSFS_DIR: sysfsDir
		});

		const callRpcd = (method, payloadObj) => {
			const input = payloadObj === undefined ? '' : (typeof payloadObj === 'string' ? payloadObj : JSON.stringify(payloadObj));
			const out = execFileSync('/bin/sh', [rpcdPath, 'call', method], {
				env: rpcdEnv,
				input,
				encoding: 'utf8'
			});
			return JSON.parse(out);
		};

		// 2a. list includes all OLT & legacy methods
		const listJson = JSON.parse(execFileSync('/bin/sh', [rpcdPath, 'list'], { env: rpcdEnv, encoding: 'utf8' }));
		assert.ok(listJson.olt_overview && listJson.olt_apply && listJson.olt_discover);
		assert.ok(listJson.status_json && listJson.cleanup_download);

		// 2b. olt_overview when stopped -> on-demand diag + status + sysfs stats
		const ovStopped = callRpcd('olt_overview');
		assert.equal(ovStopped.ok, true);
		assert.equal(ovStopped.running, false);
		assert.equal(ovStopped.source, 'on-demand');
		assert.deepEqual(ovStopped.config, { enabled: 0, mode: 'gpon', policy_mode: 'transparent' });
		assert.equal(ovStopped.sysfs.present, true);
		assert.equal(ovStopped.sysfs.client_isolate, 0);
		assert.equal(ovStopped.sysfs.isolate_drops, 6);
		assert.equal(ovStopped.sysfs.tx_drops, 4);
		assert.equal(ovStopped.sysfs.rx_drops, 2);
		assert.equal(ovStopped.diag['光模块型号'], 'UX3326S');
		assert.equal(ovStopped.status['制式编码'], 'gpon');

		// 2c. olt_overview when running with state.json -> reads snapshot directly without spawning zwrt-olt
		fs.writeFileSync(logFile, '');
		fs.writeFileSync(runningFlag, '1');
		fs.writeFileSync(stateFile, JSON.stringify({
			running: true,
			status: { '制式编码': 'xgpon', '在线从光猫数': 2, '已登记从光猫总数': 2, '已拦截横向帧数': 19, '当前活跃告警数': 1 },
			onus: { '从光猫列表': [{ '编号': 1, '序列号': 'ZTEG11223344', '厂商识别码': 'ZTEG', '状态': '业务已下发', '已桥接网口数': 4, '光链路健康': '正常', '接收光功率dBm': -17.2, '发射光功率dBm': 2.1 }] },
			alarms: { '告警列表': [{ '序号': 1, '时间戳秒': 120, '从光猫编号': 2, '序列号': 'HWTC55667788', '类型': '接收光衰预警', '级别': '预警', '当前活跃': true, '描述': '接收光功率偏弱' }] },
			diag: { '光模块型号': 'UX3326S', '硬件就绪': true, '激光已开启': true, '发射光功率dBm': 2.5, '模块温度C': 45.2, '偏置电流mA': 14.1, '供电电压V': 3.31, '光衰告警级别': '正常', '掉电复位告警': false },
			updated_at: 1765771234
		}));
		const ovSnap = callRpcd('olt_overview');
		assert.equal(ovSnap.ok, true);
		assert.equal(ovSnap.running, true);
		assert.equal(ovSnap.source, 'snapshot');
		assert.equal(ovSnap.snapshot.status['在线从光猫数'], 2);
		assert.equal(fs.readFileSync(logFile, 'utf8'), '', 'Snapshot mode must not spawn zwrt-olt');
		fs.unlinkSync(runningFlag);
		fs.unlinkSync(stateFile);

		// 2d. olt_overview hardware-absent graceful degradation
		fs.writeFileSync(path.join(tmp, 'hw_fail'), '1');
		const ovNoHw = callRpcd('olt_overview');
		assert.equal(ovNoHw.ok, true);
		assert.equal(ovNoHw.source, 'unavailable');
		assert.equal(ovNoHw.diag, null);
		assert.equal(ovNoHw.status, null);
		assert.match(ovNoHw.error, /\/dev\/peripheral/);
		fs.unlinkSync(path.join(tmp, 'hw_fail'));

		// 2e. olt_apply strict allowlist & injection rejection (must not mutate UCI/sysfs/init)
		fs.writeFileSync(logFile, '');
		const badPayloads = [
			{ enabled: 1, mode: 'gpon;id', policy_mode: 'transparent' },
			{ enabled: 1, mode: '$(whoami)', policy_mode: 'transparent' },
			{ enabled: 1, mode: 'gpon\n', policy_mode: 'transparent' },
			{ enabled: 1, mode: 'auto', policy_mode: 'transparent' },
			{ enabled: 1, mode: '', policy_mode: 'transparent' },
			{ enabled: 1, mode: 'gpon', policy_mode: 'surveillance;reboot' },
			{ enabled: 1, mode: 'gpon', policy_mode: 'bridge' },
			{ enabled: 2, mode: 'gpon', policy_mode: 'transparent' },
			{ enabled: '1;id', mode: 'gpon', policy_mode: 'transparent' },
			{ enabled: true, mode: 'gpon', policy_mode: 'transparent' },
			{ enabled: [1], mode: 'gpon', policy_mode: 'transparent' },
			'not-json-at-all'
		];
		for (const bad of badPayloads) {
			const res = callRpcd('olt_apply', bad);
			assert.equal(res.ok, false, 'Expected rejection for payload: ' + JSON.stringify(bad));
		}
		assert.equal(fs.readFileSync(logFile, 'utf8'), '', 'Rejected olt_apply inputs must never execute commands');
		assert.equal(fs.readFileSync(path.join(sysfsDir, 'fttr_client_isolate'), 'utf8').trim(), '0');

		// 2f. olt_apply start in surveillance mode -> UCI + fttr_client_isolate=1 + init start
		const applyStart = callRpcd('olt_apply', { enabled: 1, mode: 'xgpon', policy_mode: 'surveillance' });
		assert.equal(applyStart.ok, true);
		assert.equal(applyStart.enabled, 1);
		assert.equal(applyStart.mode, 'xgpon');
		assert.equal(applyStart.policy_mode, 'surveillance');
		assert.equal(applyStart.client_isolate, 1);
		assert.equal(applyStart.sysfs_applied, true);
		assert.equal(fs.readFileSync(path.join(sysfsDir, 'fttr_client_isolate'), 'utf8').trim(), '1');
		assert.match(fs.readFileSync(logFile, 'utf8'), /init start/);

		// 2g. olt_discover with valid mode & injection rejection
		const discOk = callRpcd('olt_discover', { mode: 'xgspon' });
		assert.equal(discOk.ok, true);
		assert.equal(discOk.mode, 'xgspon');
		assert.equal(discOk.result['新发现从光猫数'], 1);

		const discBad = callRpcd('olt_discover', { mode: 'gpon;touch /tmp/should-not-exist' });
		assert.equal(discBad.ok, false);

		// 2h. olt_apply stop -> fttr_client_isolate=0 + init stop + zwrt-olt laser-off + state.json cleaned
		fs.writeFileSync(stateFile, '{"running":true}');
		fs.writeFileSync(logFile, '');
		const applyStop = callRpcd('olt_apply', { enabled: 0, mode: 'xgpon', policy_mode: 'transparent' });
		assert.equal(applyStop.ok, true);
		assert.equal(applyStop.enabled, 0);
		assert.equal(applyStop.client_isolate, 0);
		assert.equal(applyStop.laser_off_called, true);
		assert.equal(fs.readFileSync(path.join(sysfsDir, 'fttr_client_isolate'), 'utf8').trim(), '0');
		assert.equal(fs.existsSync(stateFile), false, 'state.json must be removed on stop');
		const stopLog = fs.readFileSync(logFile, 'utf8');
		assert.match(stopLog, /init stop/);
		assert.match(stopLog, /zwrt-olt laser-off/);

		// 2i. Test real /etc/init.d/zwrt-olt start_service & stop_service (enabled=0 -> zero process; enabled=1 -> procd serve)
		const procdLog = path.join(tmp, 'procd.log');
		const initHarness = path.join(tmp, 'run-init.sh');
		makeExecutable(initHarness, [
			'#!/bin/sh',
			'procd_open_instance() { printf "PROCD_OPEN\\n" >> "' + procdLog + '"; }',
			'procd_set_param() { printf "PROCD_PARAM %s\\n" "$*" >> "' + procdLog + '"; }',
			'procd_close_instance() { printf "PROCD_CLOSE\\n" >> "' + procdLog + '"; }',
			'procd_add_reload_trigger() { :; }',
			'. "' + initPath + '"',
			'"$1"'
		].join('\n') + '\n');

		// With enabled=0, start_service must spawn ZERO procd instances
		fs.writeFileSync(uciFile, 'zwrt-olt.main.enabled=0\nzwrt-olt.main.mode=gpon\nzwrt-olt.main.policy_mode=transparent\n');
		fs.writeFileSync(procdLog, '');
		execFileSync('/bin/sh', [initHarness, 'start_service'], {
			env: Object.assign({}, rpcdEnv, {
				ZWRT_OLT_STATE_DIR: runDir,
				ZWRT_OLT_STATE_FILE: stateFile,
				ZWRT_OLT_ISOLATE_SYSFS: path.join(sysfsDir, 'fttr_client_isolate')
			}),
			stdio: 'pipe'
		});
		assert.equal(fs.readFileSync(procdLog, 'utf8'), '', 'init start_service must return 0 without spawning procd when enabled=0');

		// With enabled=1 + surveillance, start_service spawns serve with --enable-laser & writes isolate=1
		fs.writeFileSync(uciFile, 'zwrt-olt.main.enabled=1\nzwrt-olt.main.mode=epon-10g\nzwrt-olt.main.policy_mode=surveillance\n');
		execFileSync('/bin/sh', [initHarness, 'start_service'], {
			env: Object.assign({}, rpcdEnv, {
				ZWRT_OLT_STATE_DIR: runDir,
				ZWRT_OLT_STATE_FILE: stateFile,
				ZWRT_OLT_ISOLATE_SYSFS: path.join(sysfsDir, 'fttr_client_isolate')
			}),
			stdio: 'pipe'
		});
		const pOut = fs.readFileSync(procdLog, 'utf8');
		assert.match(pOut, /PROCD_OPEN/);
		assert.match(pOut, /--mode epon-10g serve --state-file .* --policy surveillance --isolate on --enable-laser/);
		assert.equal(fs.readFileSync(path.join(sysfsDir, 'fttr_client_isolate'), 'utf8').trim(), '1');

		// stop_service calls laser-off and cleans up state.json
		fs.writeFileSync(stateFile, '{"running":true}');
		fs.writeFileSync(logFile, '');
		execFileSync('/bin/sh', [initHarness, 'stop_service'], {
			env: Object.assign({}, rpcdEnv, {
				ZWRT_OLT_STATE_DIR: runDir,
				ZWRT_OLT_STATE_FILE: stateFile,
				ZWRT_OLT_ISOLATE_SYSFS: path.join(sysfsDir, 'fttr_client_isolate')
			}),
			stdio: 'pipe'
		});
		assert.match(fs.readFileSync(logFile, 'utf8'), /zwrt-olt laser-off/);
		assert.equal(fs.existsSync(stateFile), false);
	} finally {
		fs.rmSync(tmp, { recursive: true, force: true });
	}
}

// ── 3. Mocked DOM & Interactive Frontend Tests for olt.js ──────────────────

function makeDomEnv(rpcHandler, notices) {
	function E(tag, attr = {}, content = []) {
		const listeners = {};
		const el = {
			tag,
			attr: Object.assign({}, attr),
			style: {},
			className: attr.class || '',
			value: attr.value != null ? String(attr.value) : '',
			disabled: !!attr.disabled,
			title: attr.title || '',
			children: [],
			_text: null,
			get textContent() {
				if (this.children.length)
					return this.children.map(c => (typeof c === 'string' ? c : c.textContent)).join('');
				return this._text != null ? this._text : '';
			},
			set textContent(v) {
				this.children = [];
				this._text = String(v == null ? '' : v);
			},
			setAttribute(k, v) {
				this.attr[k] = String(v);
				if (k === 'class') this.className = String(v);
			},
			getAttribute(k) {
				return Object.prototype.hasOwnProperty.call(this.attr, k) ? this.attr[k] : null;
			},
			appendChild(c) {
				if (c === null || c === undefined || c === false || c === '')
					return;
				if (typeof c === 'string' || typeof c === 'number') {
					this.children.push(String(c));
				} else if (typeof c === 'object') {
					c.parentNode = this;
					this.children.push(c);
				}
			},
			querySelector(sel) {
				if (!sel || sel[0] !== '.')
					return null;
				const cls = sel.slice(1);
				const walk = node => {
					for (const ch of node.children) {
						if (typeof ch !== 'object') continue;
						const list = String(ch.className || '').split(/\s+/);
						if (list.includes(cls)) return ch;
						const nested = walk(ch);
						if (nested) return nested;
					}
					return null;
				};
				return walk(this);
			},
			addEventListener(type, fn) {
				listeners[type] = listeners[type] || [];
				listeners[type].push(fn);
			},
			trigger(type) {
				if (this.disabled) return;
				const fns = (listeners[type] || []).slice();
				if (typeof this.attr[type] === 'function') fns.unshift(this.attr[type]);
				for (const fn of fns) fn({ currentTarget: this, target: this });
			},
			click() { this.trigger('click'); }
		};
		[].concat(content).forEach(c => el.appendChild(c));
		return el;
	}

	const allNodes = el => {
		if (!el || typeof el !== 'object') return [];
		const out = [el];
		for (const c of el.children) {
			if (typeof c === 'object') out.push(...allNodes(c));
		}
		return out;
	};

	const head = E('head');
	const env = {
		baseclass: { extend: x => x },
		view: { extend: x => x },
		E,
		dom: {
			content(el, node) {
				el.children = [];
				el._text = null;
				[].concat(node).forEach(c => el.appendChild(c));
			}
		},
		document: {
			head,
			createElement: tag => E(tag),
			createElementNS: (_, tag) => E(tag),
			getElementById: id => head.children.find(c => c && c.id === id) || null
		},
		L: {
			resource: x => '/luci-static/resources/' + x,
			resolveDefault: (p, fb) => Promise.resolve(p).catch(() => fb)
		},
		rpc: {
			declare(spec) {
				return function() {
					const args = Array.prototype.slice.call(arguments);
					return Promise.resolve(rpcHandler(spec, args));
				};
			}
		},
		fs: { exec: async () => ({ code: 0, stdout: '' }), exec_direct: async () => null },
		ui: {
			addNotification(_, el, type) {
				notices.push([type || 'info', el.textContent]);
			}
		}
	};

	const loadModule = filePath => {
		const code = fs.readFileSync(filePath, 'utf8');
		return Function(...Object.keys(env), code)(...Object.values(env));
	};

	env.api = loadModule(apiJsPath);
	const oltView = loadModule(oltJsPath);
	return { oltView, allNodes, head };
}

async function runFrontendTests() {
	const rpcCalls = [];
	const notices = [];
	let currentOverview = {
		ok: true,
		running: false,
		source: 'unavailable',
		binary_available: true,
		config: { enabled: 0, mode: 'gpon', policy_mode: 'transparent' },
		sysfs: { present: false, client_isolate: null, isolate_drops: 0, tx_drops: 0, rx_drops: 0 },
		snapshot: null,
		diag: null,
		status: null,
		error: ''
	};

	const { oltView, allNodes, head } = makeDomEnv((spec, args) => {
		rpcCalls.push({ object: spec.object, method: spec.method, args });
		if (spec.object === 'luci.zte-pon' && spec.method === 'olt_overview')
			return currentOverview;
		if (spec.object === 'luci.zte-pon' && spec.method === 'olt_apply') {
			const [enabled, mode, policy] = args;
			currentOverview = Object.assign({}, currentOverview, {
				running: enabled === 1,
				source: enabled === 1 ? 'snapshot' : 'on-demand',
				config: { enabled, mode, policy_mode: policy },
				snapshot: enabled === 1 ? currentOverview.snapshot : null,
				sysfs: Object.assign({}, currentOverview.sysfs, {
					present: true,
					client_isolate: policy === 'surveillance' ? 1 : 0
				})
			});
			return { ok: true, enabled, mode, policy_mode: policy, client_isolate: policy === 'surveillance' ? 1 : 0 };
		}
		if (spec.object === 'luci.zte-pon' && spec.method === 'olt_discover') {
			return {
				ok: true,
				mode: args[0],
				result: { '新发现从光猫数': 1, '当前在线从光猫数': 2 }
			};
		}
		throw new Error('Unexpected RPC call: ' + spec.object + '.' + spec.method);
	}, notices);

	// 3a. Hardware offline / stopped default state
	const initial = await oltView.load();
	assert.equal(head.children.length, 1, 'ensureCss must inject zte-pon.css');
	const root = oltView.render(initial);
	const nodes = allNodes(root);

	assert.equal(nodes.some(n => n.tag === 'header'), false, 'Must never render <header> element');
	assert.equal(nodes.filter(n => String(n.className || '').split(/\s+/).includes('zont-card')).length, 4, 'Must render exactly 4 light cards');
	assert.match(root.textContent, /已停止/);
	assert.match(root.textContent, /未检测到下联光口硬件或当前未启用/);
	assert.doesNotMatch(root.textContent, /零后台进程占用|按需读取|复位引脚|初始化校验|出厂标定|当前已存制式|数据来源/, 'Decluttered OLT UI must not show internal bring-up chips or boast copy');
	assert.equal(oltView.refs.discoverBtn.disabled, true, 'Discover button must be disabled while stopped');
	assert.equal(oltView.refs.toggleBtn.textContent, '开启');
	assert.equal(oltView.refs.optModelTag.style.display, 'none', 'Model tag stays hidden until hardware is ready');
	assert.equal(oltView.refs.optAlarmBadge.style.display, 'none', 'Attenuation badge stays hidden until hardware is ready');

	const modeValues = oltView.refs.modeSelect.children.map(o => o.attr.value);
	assert.deepEqual(modeValues, ['gpon', 'xgpon', 'xgspon', 'epon-1g', 'epon-10g']);

	// 3b. Running state with UX3326 DDM, power-reset alarm, ONUs, alarms, isolation drops & XSS payload
	const xss = '<img src=x onerror=alert(1)>';
	currentOverview = {
		ok: true,
		running: true,
		source: 'snapshot',
		binary_available: true,
		config: { enabled: 1, mode: 'gpon', policy_mode: 'surveillance' },
		sysfs: { present: true, client_isolate: 1, isolate_drops: 15, tx_drops: 12, rx_drops: 3 },
		snapshot: {
			running: true,
			updated_at: 1765771234,
			diag: {
				'光模块型号': 'UX3326S',
				'硬件就绪': true,
				'gpio6已释放': true,
				'初始化校验通过': true,
				'掉电复位告警': true,
				'激光已开启': true,
				'标定已加载': true,
				'发射光功率dBm': 2.35,
				'偏置电流mA': 15.4,
				'供电电压V': 3.31,
				'模块温度C': 46.5,
				'光衰告警级别': '预警'
			},
			status: {
				'制式编码': 'gpon',
				'制式名称': 'GPON 2.5G/1.25G',
				'已初始化': true,
				'下行激光已开启': true,
				'业务模式编码': 'surveillance',
				'业务模式': '监控客户端隔离',
				'客户端横向隔离': true,
				'已拦截横向帧数': 15,
				'已登记从光猫总数': 2,
				'在线从光猫数': 2,
				'当前活跃告警数': 2
			},
			onus: {
				'从光猫列表': [
					{
						'编号': 1, '序列号': 'ZTEG12345678', '厂商识别码': 'ZTEG', '状态': '业务已下发',
						'已桥接网口数': 4, '光链路健康': '正常', '接收光功率dBm': -18.25, '发射光功率dBm': 2.10
					},
					{
						'编号': 2, '序列号': 'HWTC' + xss, '厂商识别码': 'HWTC', '状态': '已上线',
						'已桥接网口数': 1, '光链路健康': '预警', '接收光功率dBm': -28.40, '发射光功率dBm': 1.80
					}
				]
			},
			alarms: {
				'告警列表': [
					{
						'序号': 1, '时间戳秒': 1765771200, '从光猫编号': 2, '序列号': 'HWTC00000002',
						'类型': '接收光衰预警', '级别': '预警', '当前活跃': true, '描述': '光功率偏弱 ' + xss
					},
					{
						'序号': 2, '时间戳秒': 95, '从光猫编号': 3, '序列号': 'FHTT00000003',
						'类型': '断纤告警', '级别': '严重', '当前活跃': true, '描述': '下挂光猫信号丢失'
					}
				]
			}
		}
	};

	await oltView.refreshOverview(true);
	const r = oltView.refs;
	assert.equal(r.toggleBtn.textContent, '停止');
	assert.equal(r.discoverBtn.disabled, false);
	assert.equal(r.optModelTag.style.display, '', 'Model tag must show when hardware is ready');
	assert.equal(r.optModelTag.textContent, 'UX3326S');
	assert.equal(r.optAlarmBadge.style.display, '', 'Attenuation badge must show when hardware is ready');
	assert.match(r.optAlarmBadge.textContent, /光衰预警/);
	assert.equal(r.kpiTxVal.textContent, '+2.35 dBm');
	assert.equal(r.kpiTempVal.textContent, '46.5 °C');
	assert.equal(r.kpiBiasVal.textContent, '15.4 mA');
	assert.equal(r.kpiVccVal.textContent, '3.31 V');
	assert.equal(r.optResetBadge.style.display, '', 'Power-reset alarm badge must be visible');
	assert.match(r.onuCountBadge.textContent, /在线 2 \/ 2/);
	assert.match(r.alarmCountBadge.textContent, /2 条告警/);
	assert.match(r.isolateDropsBadge.textContent, /拦截横向帧 15/);

	const onuRows = allNodes(r.onuTableWrap).filter(n => n.tag === 'tbody')[0].children;
	assert.equal(onuRows.length, 2);
	assert.equal(allNodes(r.onuTableWrap).some(n => n.tag === 'img'), false, 'XSS payload in SN must never create DOM elements');
	const alarmRows = allNodes(r.alarmTableWrap).filter(n => n.tag === 'tbody')[0].children;
	assert.equal(alarmRows.length, 2);
	assert.equal(allNodes(r.alarmTableWrap).some(n => n.tag === 'img'), false, 'XSS payload in alarm description must never create DOM elements');

	// 3c. Mode dropdown + isolation card switching + Save & Apply
	r.modeSelect.value = 'xgpon';
	r.modeSelect.trigger('change');
	const transpCard = r.policyCards.find(c => c.policyValue === 'transparent').el;
	const survCard = r.policyCards.find(c => c.policyValue === 'surveillance').el;
	transpCard.click();
	assert.equal(transpCard.getAttribute('aria-checked'), 'true');
	assert.equal(survCard.getAttribute('aria-checked'), 'false');

	rpcCalls.length = 0;
	await oltView.applySettings(null);
	const applyCall = rpcCalls.find(c => c.method === 'olt_apply');
	assert.deepEqual(applyCall.args, [1, 'xgpon', 'transparent']);

	// Switch back to surveillance and run discover
	survCard.click();
	await oltView.applySettings(null);
	rpcCalls.length = 0;
	await oltView.runDiscover();
	const discCall = rpcCalls.find(c => c.method === 'olt_discover');
	assert.deepEqual(discCall.args, ['xgpon']);
	assert.match(notices.at(-1)[1], /新发现 1 台/);

	// 3d. One-click Stop button calls olt_apply(0, ...) and clears running state
	rpcCalls.length = 0;
	await oltView.applySettings(0);
	const stopCall = rpcCalls.find(c => c.method === 'olt_apply');
	assert.deepEqual(stopCall.args, [0, 'xgpon', 'surveillance']);
	assert.equal(r.toggleBtn.textContent, '开启');
	assert.equal(r.discoverBtn.disabled, true);
	assert.match(notices.at(-1)[1], /下联光口已停止/);

	// 3e. Initial load() -> render() when OLT is already running must preserve ONUs & alarms (no double-normalization loss)
	currentOverview = {
		ok: true,
		running: true,
		source: 'snapshot',
		binary_available: true,
		config: { enabled: 1, mode: 'gpon', policy_mode: 'surveillance' },
		sysfs: { present: true, client_isolate: 1, isolate_drops: 7, tx_drops: 5, rx_drops: 2 },
		snapshot: {
			running: true,
			diag: { '光模块型号': 'UX3326S', '硬件就绪': true, '激光已开启': true, '发射光功率dBm': 2.4, '偏置电流mA': 14.2, '供电电压V': 3.31, '模块温度C': 41.5, '光衰告警级别': '正常' },
			status: { '制式编码': 'gpon', '在线从光猫数': 1, '已登记从光猫总数': 1, '当前活跃告警数': 1 },
			onus: {
				'从光猫列表': [
					{ '编号': 1, '序列号': 'ZTEG12345678', '厂商识别码': 'ZTEG', '状态': '业务已下发', '已桥接网口数': 4, '光链路健康': '正常', '接收光功率dBm': -18.1, '发射光功率dBm': 2.1 }
				]
			},
			alarms: {
				'告警列表': [
					{ '序号': 1, '时间戳秒': 120, '从光猫编号': 1, '序列号': 'ZTEG12345678', '类型': '温度偏高', '级别': '预警', '当前活跃': true, '描述': '光模块温度偏高' }
				]
			}
		}
	};
	const freshLoaded = await oltView.load();
	oltView.render(freshLoaded);
	assert.equal(allNodes(oltView.refs.onuTableWrap).filter(n => n.tag === 'tbody')[0].children.length, 1, 'Initial load->render must preserve ONU rows');
	assert.equal(allNodes(oltView.refs.alarmTableWrap).filter(n => n.tag === 'tbody')[0].children.length, 1, 'Initial load->render must preserve alarm rows');
}

async function main() {
	runRpcdAndInitTests();
	await runFrontendTests();
	console.log('PASS: Mini-OLT UI rendering, rpcd/ubus allowlist, fttr_client_isolate sync, init zero-resident guard & XSS safety');
}

main().catch(err => {
	console.error(err);
	process.exitCode = 1;
});
