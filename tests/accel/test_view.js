'use strict';
// LuCI view with offline RPC and form fixtures, run with node tests/accel/test_view.js.
const assert = require('node:assert/strict');
const path = require('node:path');
const src = require('node:fs').readFileSync(path.resolve(__dirname,
	'../../package/zte/luci-app-zte-sqm/htdocs/luci-static/resources/view/network/zte-sqm.js'), 'utf8');
const calls = [], notices = [];
let config = { enabled: '1' }, sqm = { available: false };
let data = {}, edits = {}, results = [], changes = {}, fields, inFlight = false;
const api = {
	async exec_direct(cmd) { return cmd.endsWith('status') ? data : sqm; },
	async exec(cmd, args) {
		if (args[0] === 'status') return { code: 1 };
		assert.equal(inFlight, false, 'parallel setters');
		inFlight = true;
		calls.push(args.join(' '));
		await Promise.resolve();
		inFlight = false;
		return results.shift() || { code: 0, stdout: '{"ok":true}' };
	}
};
const form = { Map: class {
	constructor() { fields = {}; }
	section() {
		return { tab() {}, taboption(tab, type, name) {
			return fields[name] = { option: name, choices: {}, value(k, v) { this.choices[k] = v; }, formvalue() { return config[name]; } };
		} };
	}
	async render() { return { tag: 'div', children: [] }; }
	async save(cb) {
		for (const key in edits) fields[key].write('wan', edits[key]);
		if (cb) cb();
	}
	reset() {}
} };
const stubs = {
	E: (tag, props, children) => ({ tag, children }),
	view: { extend: obj => obj }, L: { resource: s => s, hasViewPermission: () => true },
	document: { createTextNode: s => s, createElementNS: () => ({ appendChild() {}, setAttribute() {} }) },
	fs: api, dom: { content() {} }, form, widgets: {},
	rpc: { declare: () => async config => calls.push('commit ' + config) },
	uci: { load: async () => {}, changes: async () => changes, get: (_, sid, name) => name ? config[name] : config },
	ui: { createHandlerFn() {}, changes: { init() {} },
		addNotification: (_, el, type) => notices.push([type, el.children]) }
};
const newPage = () => Function(...Object.keys(stubs), src)(...Object.values(stubs));
const page = newPage();
const text = node => JSON.stringify(node);
(async () => {
	await page.render({ npu: {}, sqm: {} });
	// Pure-config page: removed status display boards must not be present
	assert.equal(page.buildHeaderBadges, undefined);
	assert.equal(page.buildLiveStatusNode, undefined);
	assert.equal(page.buildLinkStatus, undefined);
	assert.equal(page.buildWifiStatus, undefined);
	assert.equal(fields._live_queues, undefined);
	assert.equal(fields._hw_summary, undefined);
	assert.equal(fields._npu_offload, undefined);
	assert.equal(fields.enabled.default, '0');
	assert.equal(fields.autorate.default, '0');
	assert.equal(fields.enable_custom_oaf.default, '1');
	assert.match(fields.trust_dscp.choices['1'], /仅信任白名单/);
	assert.match(fields.trust_dscp.choices['2'], /所有内网/);
	assert.deepEqual(Object.keys(fields.profile.choices), ['smart', 'balanced']);
	assert.deepEqual(Object.keys(fields.ds_bt_mode.choices), ['auto', 'police', 'software', 'off']);
	assert.deepEqual(Object.keys(fields.sensitivity.choices), ['conservative', 'medium', 'high']);
	assert.equal(Object.keys(fields.wan_weights.choices).length, 4);
	for (const weights of Object.keys(fields.wan_weights.choices))
		assert.equal(fields.wan_weights.validate('wan', weights), true);
	for (const weights of ['1 2 3', '0 1 2 3 4 5 6 7', '1 2 3 4 5 6 7 262144'])
		assert.notEqual(fields.wan_weights.validate('wan', weights), true);
	assert.notEqual(fields.upload.validate('wan', '63'), true);
	assert.equal(fields.upload.validate('wan', '0'), true);
	assert.equal(fields.autorate_reflectors.placeholder, '223.5.5.5 119.29.29.29 114.114.114.114');
	assert.equal(src.includes('1.1.1.1'), false, 'zte-sqm.js must not contain hardcoded 1.1.1.1');
	assert.equal(fields.autorate_inc_ms.datatype, 'range(1,500)');
	assert.equal(fields.autorate_dec_ms.datatype, 'range(1,1000)');
	config = { enabled: '1', autorate: '1', upload: '0', download: '0',
		autorate_inc_ms: '10', autorate_dec_ms: '12',
		autorate_max_pct: '105', autorate_min_pct: '80',
		ds_bt_mode: 'strict', profile: 'esports', sensitivity: 'low' };
	assert.equal(fields.autorate_inc_ms.validate('wan', '10'), true);
	assert.notEqual(fields.autorate_inc_ms.validate('wan', '15'), true);
	assert.equal(fields.autorate_dec_ms.validate('wan', '12'), true);
	assert.notEqual(fields.autorate_dec_ms.validate('wan', '8'), true);
	const standbyBanner = fields._autorate_standby_note.renderWidget();
	assert.match(standbyBanner.textContent, /带宽上限均为 0.*待机/);
	delete config.autorate;
	assert.equal(fields.profile.cfgvalue('wan'), 'smart');
	assert.equal(fields.ds_bt_mode.cfgvalue('wan'), 'auto');
	assert.equal(fields.sensitivity.cfgvalue('wan'), 'medium');
	assert.equal(fields.autorate_max_pct.cfgvalue('wan'), '105');
	assert.equal(fields.autorate_max_pct.placeholder, '105');
	assert.equal(fields.autorate_max_pct.datatype, 'range(10,120)');
	assert.notEqual(fields.autorate_max_pct.validate('wan', '70'), true);
	config.autorate_max_pct = '130';
	assert.equal(fields.autorate_max_pct.cfgvalue('wan'), '120');
	await page.render({ npu: { system: {}, offload: {
		flow_offloading: true, flow_offloading_hw: false, fullcone: 0
	} } });
	edits = { _npu_offload: '0' };
	await page.handleSaveApply();
	assert.deepEqual(calls, [], 'unchanged checkbox must not disable software offload');
	edits = { _npu_offload: '1', _npu_fullcone: '2' };
	await assert.rejects(page.handleSave(), /不能暂存/);
	changes = { firewall: [{}] };
	await page.handleSaveApply();
	assert.match(notices.at(-1)[1], /防火墙另有待应用/);
	assert.deepEqual(calls, []);
	changes = {};
	for (const result of [{ code: 1 }, { code: 0, stdout: '{"ok":false}' }, { code: 0, stdout: '' }]) {
		results = [result];
		await page.handleSaveApply();
		assert.deepEqual(calls.splice(0), ['set-offload 1']);
		assert.equal(notices.at(-1)[0], 'error');
	}
	await page.handleSaveApply();
	assert.match(notices.at(-1)[1], /回读/);
	calls.length = 0;
	data = { system: {}, offload: {
		flow_offloading: true, flow_offloading_hw: true, ready: true, flowtable_hw: true, fullcone: 2, fullcone_active: true
	} };
	await page.handleSaveApply();
	assert.deepEqual(calls.splice(0), ['set-offload 1', 'set-fullcone 2']);
	assert.equal(notices.at(-1)[0], 'info');
	data.offload.flowtable_hw = null;
	await page.render({ npu: { system: {}, offload: {
		flow_offloading: false, flow_offloading_hw: false, fullcone: 0
	} } });
	edits = { _npu_offload: '1' };
	await page.handleSaveApply();
	assert.match(notices.at(-1)[1], /回读/);
	assert.deepEqual(calls.splice(0), ['set-offload 1']);
	data.system = { cpu_gov: 'performance', cpu_saved_gov: 'schedutil', cpu_configurable: true,
		cpu_avail_govs: 'performance schedutil', cpu_avail_freqs: '500000 688128 1000000 1100000 1200000 1300000',
		cpu_min_khz: 688128, cpu_saved_min: '688128', cpu_max_khz: 1200000, cpu_saved_max: '1200000' };
	data.offload.tcp_cc = 'reno';
	data.offload.tcp_available = 'reno cubic';
	await page.render({ npu: data });
	assert.deepEqual(Object.keys(fields._npu_tcp_cc.choices), ['reno', 'cubic']);
	assert.equal(fields._npu_cpu_gov.cfgvalue(), 'schedutil');
	assert.match(fields._npu_cpu_gov.choices.performance, /电竞定频.*1200 MHz/);
	assert.equal(fields._npu_cpu_min.cfgvalue(), '688128');
	assert.equal(fields._npu_cpu_max.cfgvalue(), '1200000');
	assert.deepEqual(Object.keys(fields._npu_cpu_max.choices), ['500000', '688128', '1000000', '1100000', '1200000']);
	assert.deepEqual(Object.keys(fields._npu_cpu_min.choices), ['500000', '688128', '1000000', '1100000', '1200000']);
	assert.notEqual(fields._npu_cpu_min.validate('wan', '1200000'), '最低频率不得高于最高频率上限。');
	config._npu_cpu_max = '1000000';
	config._npu_cpu_min = '688128';
	assert.notEqual(fields._npu_cpu_min.validate('wan', '1200000'), true);
	assert.notEqual(fields._npu_cpu_max.validate('wan', '500000'), true);
	edits = { _npu_cpu_max: '1000000' };
	data.system.cpu_max_khz = 1000000;
	await page.handleSaveApply();
	assert.deepEqual(calls.splice(0), ['set-cpufreq - 1000000']);
	assert.match(notices.at(-1)[1], /回读/);
	data.system.cpu_saved_max = '1000000';
	await page.handleSaveApply();
	assert.deepEqual(calls.splice(0), ['set-cpufreq - 1000000']);
	assert.equal(notices.at(-1)[0], 'info');
	edits = { _npu_cpu_min: '500000' };
	data.system.cpu_min_khz = 500000;
	data.system.cpu_saved_min = '500000';
	await page.handleSaveApply();
	assert.deepEqual(calls.splice(0), ['set-cpufreq - - 500000']);
	assert.equal(notices.at(-1)[0], 'info');
	edits = { _npu_cpu_gov: 'schedutil', _npu_cpu_max: '1200000', _npu_cpu_min: '688128' };
	data.system.cpu_gov = 'schedutil';
	data.system.cpu_saved_gov = 'schedutil';
	data.system.cpu_max_khz = 1200000;
	data.system.cpu_saved_max = '1200000';
	data.system.cpu_min_khz = 688128;
	data.system.cpu_saved_min = '688128';
	await page.handleSaveApply();
	assert.deepEqual(calls.splice(0), ['set-cpufreq schedutil 1200000 688128']);
	assert.equal(notices.at(-1)[0], 'info');
	edits = {};
	changes = { firewall: [{}], 'sqm-npu': [{}] };
	await page.handleSaveApply();
	assert.deepEqual(calls, ['commit sqm-npu', 'apply']);
	assert.match(notices.at(-1)[1], /智能流控启用状态未能确认/);
	assert.equal(page.sqmNeedsApply, true, 'failed apply after commit must mark retry needed');
	assert.match(text(page.buildSqmRetryBanner()), /重试应用智能流控/);
	// Subsequent handleSaveApply with zero pending UCI changes must still retry SQM apply
	calls.length = 0;
	changes = {};
	sqm = {
		available: true,
		qos_available: true,
		classifier_available: true,
		experimental_sqm: 'Y',
		queue_split: false,
		config: { enabled: 0, domain_rules: 0, sig_rules: 0 },
		shapers: [],
		queues: []
	};
	config.profile = 'balanced';
	await page.handleSaveApply();
	assert.deepEqual(calls, ['apply'], 'retry must re-run apply without re-committing UCI');
	assert.equal(notices.at(-1)[0], 'info');
	assert.equal(page.sqmNeedsApply, false);
	assert.equal(page.buildSqmRetryBanner(), '');

	// Balanced mode with stale queue_split=true must be rejected
	calls.length = 0;
	changes = { 'sqm-npu': [{}] };
	sqm.queue_split = true;
	await page.handleSaveApply();
	assert.equal(notices.at(-1)[0], 'error');
	assert.match(notices.at(-1)[1], /分流状态与当前模式或规则不一致/);
	assert.equal(page.sqmNeedsApply, true);

	// Explicit retrySqmApply succeeds once queue_split matches balanced mode (false)
	calls.length = 0;
	changes = {};
	sqm.queue_split = false;
	await page.retrySqmApply();
	assert.deepEqual(calls, ['apply']);
	assert.equal(notices.at(-1)[0], 'info');
	assert.equal(page.sqmNeedsApply, false);

	// Smart mode with active rules requires queue_split=true; mismatch fails and sets retry
	changes = { 'sqm-npu': [{}] };
	config.profile = 'smart';
	sqm = {
		available: true,
		qos_available: true,
		classifier_available: true,
		experimental_sqm: 'Y',
		queue_split: false,
		config: { enabled: 1, domain_rules: 12, sig_rules: 3 },
		shapers: [],
		queues: []
	};
	await page.handleSaveApply();
	assert.equal(notices.at(-1)[0], 'error');
	assert.match(notices.at(-1)[1], /分流状态与当前模式或规则不一致/);
	assert.equal(page.sqmNeedsApply, true);

	// Smart mode with 0 rules requires queue_split=false; stale queue_split=true rejected
	sqm.config.domain_rules = 0;
	sqm.config.sig_rules = 0;
	sqm.queue_split = true;
	await page.retrySqmApply();
	assert.equal(notices.at(-1)[0], 'error');
	assert.match(notices.at(-1)[1], /分流状态与当前模式或规则不一致/);

	// Failed classifier snapshot rejected even if available=true
	sqm.classifier_available = false;
	sqm.queue_split = false;
	await page.retrySqmApply();
	assert.equal(notices.at(-1)[0], 'error');
	assert.match(notices.at(-1)[1], /智能流控启用状态未能确认/);

	// Smart mode with active rules + queue_split=true + both snapshots succeeds
	sqm = {
		available: true,
		qos_available: true,
		classifier_available: true,
		experimental_sqm: 'Y',
		queue_split: true,
		config: { enabled: 1, domain_rules: 12, sig_rules: 3 },
		shapers: [],
		queues: []
	};
	await page.retrySqmApply();
	assert.equal(notices.at(-1)[0], 'info');
	assert.equal(page.sqmNeedsApply, false);

	// Build a new LuCI view on every load: no old retry flag or pending UCI edits.
	async function freshPage(needsApply) {
		const fresh = newPage();
		const rendered = await fresh.render(await fresh.load());
		assert.equal(fresh.sqmNeedsApply, needsApply);
		assert.equal(text(rendered).includes('重试应用智能流控'), needsApply);
		return fresh;
	}
	changes = {};
	calls.length = 0;
	config.upload = '60000';
	config.download = '800000';
	sqm.config.wan_phys = 'pon';
	const wan = { iface: 'pon', queue: 'port', rate_kbps: 50000 };
	const lan = { iface: 'lan-cpu0', queue: 'port', rate_kbps: 800000 };
	const q0 = { iface: 'pon', queue: 0, rate_kbps: 15000 };
	sqm.shapers = [wan, q0, lan];
	const reloaded = await freshPage(true);
	await reloaded.handleSaveApply();
	assert.deepEqual(calls.splice(0), ['apply'], 'reload must retry without another commit');
	assert.match(notices.at(-1)[1], /实际带宽上限/);
	assert.equal(reloaded.sqmNeedsApply, true);
	wan.rate_kbps = 60000;
	await reloaded.retrySqmApply();
	assert.equal(reloaded.sqmNeedsApply, false);
	await freshPage(false);
	lan.rate_kbps = 750000;
	await freshPage(true);
	sqm.shapers = [wan, q0];
	await freshPage(true);
	config.download = '0';
	await freshPage(false);
	sqm.shapers.push(lan);
	await freshPage(true); // A zero limit should have removed the LAN shaper.
	config.download = '750000';
	lan.applied = false;
	await freshPage(true);
	lan.applied = true;
	lan.uncertain = true;
	await freshPage(true);
	lan.uncertain = false;
	config.autorate = '1';
	sqm.autorate = { running: true, ul_kbps: 45000, dl_kbps: 700000 };
	wan.rate_kbps = 45000;
	lan.rate_kbps = 700000;
	sqm.config.effective_upload = 60000;
	sqm.config.effective_download = 750000;
	await freshPage(false); // Autorate legitimately adjusted both port limits.
	config.upload = '65000';
	await freshPage(true); // Autorate is still running on the previous base.
	delete sqm.config.effective_upload;
	delete sqm.config.effective_download;
	delete sqm.autorate;
	sqm.shapers = [];

	// Autorate standby warning still emitted on successful SQM apply
	changes = { 'sqm-npu': [{}] };
	config.autorate = '1';
	config.upload = '0';
	config.download = '0';
	await page.handleSaveApply();
	assert.equal(notices.at(-1)[0], 'warning');
	assert.match(notices.at(-1)[1], /带宽上限均为 0.*待机/);

	// applying flag MUST clear in finally even when refreshStatus() rejects during error handling
	const origRefresh = page.refreshStatus;
	page.refreshStatus = () => Promise.reject(new Error('status refresh boom'));
	changes = { 'sqm-npu': [{}] };
	results = [{ code: 1 }];
	await page.handleSaveApply();
	assert.equal(page.applying, false, 'handleSaveApply must clear applying even when refreshStatus rejects');
	results = [{ code: 1 }];
	await page.retrySqmApply();
	assert.equal(page.applying, false, 'retrySqmApply must clear applying even when refreshStatus rejects');
	page.refreshStatus = origRefresh;

	console.log('LuCI status, save, error and readback fixtures passed');
})().catch(err => { console.error(err); process.exitCode = 1; });
