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
	document: { createElementNS: () => ({ appendChild() {}, setAttribute() {} }) },
	fs: api, dom: { content() {} }, form, widgets: {},
	rpc: { declare: () => async config => calls.push('commit ' + config) },
	uci: { changes: async () => changes, get: (_, sid, name) => config[name] },
	ui: { createHandlerFn() {}, changes: { init() {} },
		addNotification: (_, el, type) => notices.push([type, el.children]) }
};
const page = Function(...Object.keys(stubs), src)(...Object.values(stubs));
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
	sqm = { available: true, experimental_sqm: 'Y', config: { enabled: 0 }, queues: [] };
	config.profile = 'balanced';
	await page.handleSaveApply();
	assert.equal(notices.at(-1)[0], 'info');
	config.profile = 'smart';
	await page.handleSaveApply();
	assert.equal(notices.at(-1)[0], 'error');
	sqm.config.enabled = 1;
	await page.handleSaveApply();
	assert.equal(notices.at(-1)[0], 'info');
	config.autorate = '1';
	config.upload = '0';
	config.download = '0';
	await page.handleSaveApply();
	assert.equal(notices.at(-1)[0], 'warning');
	assert.match(notices.at(-1)[1], /带宽上限均为 0.*待机/);
	console.log('LuCI status, save, error and readback fixtures passed');
})().catch(err => { console.error(err); process.exitCode = 1; });
