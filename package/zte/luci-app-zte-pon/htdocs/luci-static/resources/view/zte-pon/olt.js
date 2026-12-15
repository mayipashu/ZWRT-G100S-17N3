'use strict';
'require view';
'require dom';
'require rpc';
'require zte-pon.api as api';

var callOltOverview = rpc.declare({
	object: 'luci.zte-pon',
	method: 'olt_overview',
	expect: { '': {} }
});

var callOltApply = rpc.declare({
	object: 'luci.zte-pon',
	method: 'olt_apply',
	params: [ 'enabled', 'mode', 'policy_mode' ],
	expect: { '': {} }
});

var callOltDiscover = rpc.declare({
	object: 'luci.zte-pon',
	method: 'olt_discover',
	params: [ 'mode' ],
	expect: { '': {} }
});

var OLT_MODE_OPTIONS = [
	{ value: 'gpon', label: 'GPON 2.5G/1.25G' },
	{ value: 'xgpon', label: 'XG-PON 10G/2.5G' },
	{ value: 'xgspon', label: 'XGS-PON 对称 10G' },
	{ value: 'epon-1g', label: '1G-EPON' },
	{ value: 'epon-10g', label: '10G-EPON' }
];

var OLT_MODE_LABELS = {
	'gpon': 'GPON 2.5G/1.25G',
	'gpon-sym': 'GPON-SYM 2.5G 对称',
	'xgpon': 'XG-PON 10G/2.5G',
	'xgspon': 'XGS-PON 对称 10G',
	'epon-1g': '1G-EPON',
	'epon-10g': '10G-EPON'
};

var OLT_POLICIES = [
	{
		value: 'transparent',
		title: '通用透明桥接（下挂光猫可互通）',
		tag: '透明互通',
		desc: '关闭下联客户端隔离，各下挂光猫与局域网设备可直接互访，适合家庭房间拓展与旧光猫复用。'
	},
	{
		value: 'surveillance',
		title: '监控客户端隔离（各点位仅通主路由、防横向互访）',
		tag: '隔离保护',
		desc: '开启底层客户端隔离，各监控点位仅能与主路由或录像机通信，阻断终端间横向互访与广播风暴。'
	}
];

function pad2(n) {
	return n < 10 ? ('0' + n) : String(n);
}

function setText(el, txt) {
	var s = (txt !== null && txt !== undefined && txt !== '') ? String(txt) : '-';
	if (el && el.textContent !== s)
		el.textContent = s;
}

function makeBadgeRef(tone, text, showDot) {
	var cls = 'zont-pill' + (tone && tone !== 'muted' ? (' is-' + tone) : '');
	var children = [];
	if (showDot !== false)
		children.push(E('span', { 'class': 'zont-dot' }));
	children.push(E('span', { 'class': 'zont-pill-txt' }, String(text || '-')));
	return E('span', { 'class': cls }, children);
}

function setBadge(el, tone, text) {
	if (!el)
		return;
	var cls = 'zont-pill' + (tone && tone !== 'muted' ? (' is-' + tone) : '');
	if (el.className !== cls)
		el.className = cls;
	var span = el.querySelector ? el.querySelector('.zont-pill-txt') : null;
	if (span)
		setText(span, text);
	else
		setText(el, text);
}

function fmtMetric(val, digits, unit) {
	var num = (val === null || val === undefined || val === '') ? NaN : Number(val);
	if (!isFinite(num))
		return '-- ' + unit;
	return num.toFixed(digits) + ' ' + unit;
}

function fmtAlarmTime(tsSec) {
	var n = (tsSec === null || tsSec === undefined || tsSec === '') ? NaN : Number(tsSec);
	if (!isFinite(n) || n <= 0)
		return '-';
	if (n >= 1000000000) {
		var d = new Date(n * 1000);
		return d.getFullYear() + '-' + pad2(d.getMonth() + 1) + '-' + pad2(d.getDate()) + ' ' +
			pad2(d.getHours()) + ':' + pad2(d.getMinutes()) + ':' + pad2(d.getSeconds());
	}
	var sec = Math.floor(n);
	if (sec >= 3600)
		return Math.floor(sec / 3600) + '小时 ' + Math.floor((sec % 3600) / 60) + '分';
	if (sec >= 60)
		return Math.floor(sec / 60) + '分 ' + (sec % 60) + '秒';
	return sec + ' 秒';
}

function modeText(code) {
	return OLT_MODE_LABELS[code] || (code ? String(code) : 'GPON 2.5G/1.25G');
}

function policyText(code) {
	return code === 'surveillance'
		? '监控客户端隔离（各点位仅通主路由、防横向互访）'
		: '通用透明桥接（下挂光猫可互通）';
}

function alarmLevelTone(level) {
	var s = String(level || '');
	if (s.indexOf('告警') >= 0 || s.indexOf('严重') >= 0 || s.indexOf('紧急') >= 0 || s.indexOf('异常') >= 0)
		return 'err';
	if (s.indexOf('预警') >= 0 || s.indexOf('警告') >= 0 || s.indexOf('偏弱') >= 0 || s.indexOf('注意') >= 0)
		return 'warn';
	if (s.indexOf('正常') >= 0 || s.indexOf('良好') >= 0)
		return 'ok';
	if (s.indexOf('提示') >= 0 || s.indexOf('信息') >= 0)
		return 'info';
	return 'muted';
}

function onuStateTone(stateText) {
	var s = String(stateText || '');
	if (s.indexOf('在线') >= 0 || s.indexOf('已下发') >= 0 || s.indexOf('就绪') >= 0 || s.indexOf('正常') >= 0)
		return 'ok';
	if (s.indexOf('断纤') >= 0 || s.indexOf('掉电') >= 0 || s.indexOf('离线') >= 0 || s.indexOf('异常') >= 0)
		return 'err';
	if (s.indexOf('测距') >= 0 || s.indexOf('发现') >= 0 || s.indexOf('注册') >= 0 || s.indexOf('激活') >= 0)
		return 'warn';
	return 'muted';
}

function normalizeOverview(raw) {
	var data = (raw && typeof raw === 'object') ? raw : {};
	var cfg = (data.config && typeof data.config === 'object') ? data.config : {};
	var sysfs = (data.sysfs && typeof data.sysfs === 'object') ? data.sysfs : {};
	var snap = (data.snapshot && typeof data.snapshot === 'object') ? data.snapshot : null;

	var enabled = api.flagOn(cfg.enabled) ? 1 : 0;
	var mode = (typeof cfg.mode === 'string' && OLT_MODE_LABELS[cfg.mode]) ? cfg.mode : 'gpon';
	var policyMode = cfg.policy_mode === 'surveillance' ? 'surveillance' : 'transparent';

	var running = (data.running !== undefined && data.running !== null)
		? api.flagOn(data.running)
		: !!(snap && api.flagOn(snap.running));
	var activeSnap = running ? snap : null;
	var status = (activeSnap && activeSnap.status && typeof activeSnap.status === 'object')
		? activeSnap.status
		: ((data.status && typeof data.status === 'object') ? data.status : null);
	var diag = (activeSnap && activeSnap.diag && typeof activeSnap.diag === 'object')
		? activeSnap.diag
		: ((data.diag && typeof data.diag === 'object')
			? data.diag
			: ((status && status['光模块'] && typeof status['光模块'] === 'object') ? status['光模块'] : null));
	var onusObj = (activeSnap && activeSnap.onus && typeof activeSnap.onus === 'object')
		? activeSnap.onus
		: ((data.onus && typeof data.onus === 'object') ? data.onus : null);
	var alarmsObj = (activeSnap && activeSnap.alarms && typeof activeSnap.alarms === 'object')
		? activeSnap.alarms
		: ((data.alarms && typeof data.alarms === 'object') ? data.alarms : null);

	var onuList = (onusObj && Array.isArray(onusObj['从光猫列表'])) ? onusObj['从光猫列表'] : [];
	var alarmList = (alarmsObj && Array.isArray(alarmsObj['告警列表'])) ? alarmsObj['告警列表'] : [];

	var isolateDrops = null;
	if (status && status['已拦截横向帧数'] != null && isFinite(Number(status['已拦截横向帧数'])))
		isolateDrops = Number(status['已拦截横向帧数']);
	else if (sysfs.isolate_drops != null && isFinite(Number(sysfs.isolate_drops)))
		isolateDrops = Number(sysfs.isolate_drops);

	var kernelIsolate = null;
	if (sysfs.client_isolate === 0 || sysfs.client_isolate === 1 || sysfs.client_isolate === '0' || sysfs.client_isolate === '1')
		kernelIsolate = Number(sysfs.client_isolate) === 1;
	else if (status && typeof status['客户端横向隔离'] === 'boolean')
		kernelIsolate = status['客户端横向隔离'];

	return {
		ok: data.ok !== false,
		running: running,
		source: typeof data.source === 'string' ? data.source : 'unavailable',
		binaryAvailable: data.binary_available !== false,
		config: {
			enabled: enabled,
			mode: mode,
			policy_mode: policyMode
		},
		sysfs: {
			present: api.flagOn(sysfs.present),
			clientIsolate: kernelIsolate,
			isolateDrops: isolateDrops != null ? isolateDrops : 0,
			txDrops: isFinite(Number(sysfs.tx_drops)) ? Number(sysfs.tx_drops) : 0,
			rxDrops: isFinite(Number(sysfs.rx_drops)) ? Number(sysfs.rx_drops) : 0
		},
		status: status,
		diag: diag,
		onuList: onuList,
		alarmList: alarmList,
		updatedAt: snap && snap.updated_at != null ? snap.updated_at : null,
		hwError: typeof data.error === 'string' ? data.error : ''
	};
}

function renderOnusTable(list, running) {
	if (!Array.isArray(list) || !list.length) {
		return E('div', { 'class': 'zont-empty' }, running
			? '当前暂未发现在线下挂光猫。请确认下联尾纤连接正常且从光猫已通电，点击上方「扫描下挂光猫」可手动触发一次发现。'
			: '下联光口当前已停止，无在线下挂光猫。开启下联光口并接入旧光猫后，这里会展示在线设备与光功率信息。');
	}

	return E('div', { 'class': 'zont-table-wrap' }, [
		E('table', { 'class': 'zont-table' }, [
			E('thead', {}, [
				E('tr', {}, [
					E('th', {}, '编号'),
					E('th', {}, '序列号 (SN)'),
					E('th', {}, '厂商码'),
					E('th', {}, '当前状态'),
					E('th', {}, '接收光功率'),
					E('th', {}, '发射光功率'),
					E('th', {}, '光链路健康'),
					E('th', {}, '已桥接网口数')
				])
			]),
			E('tbody', {}, list.map(function(item) {
				var idTxt = item && item['编号'] != null ? ('#' + item['编号']) : '-';
				var snTxt = (item && item['序列号']) ? String(item['序列号']) : '-';
				var vendorTxt = (item && item['厂商识别码']) ? String(item['厂商识别码']) : '-';
				var stateTxt = (item && item['状态']) ? String(item['状态']) : '未知';
				var rxTxt = fmtMetric(item ? item['接收光功率dBm'] : null, 2, 'dBm');
				var txTxt = fmtMetric(item ? item['发射光功率dBm'] : null, 2, 'dBm');
				var healthTxt = (item && item['光链路健康']) ? String(item['光链路健康']) : '未知';
				var uniCnt = (item && item['已桥接网口数'] != null && isFinite(Number(item['已桥接网口数'])))
					? (String(item['已桥接网口数']) + ' 口') : '-';

				return E('tr', {}, [
					E('td', { 'class': 'zont-mono' }, idTxt),
					E('td', { 'class': 'zont-mono' }, snTxt),
					E('td', { 'class': 'zont-mono' }, vendorTxt),
					E('td', {}, api.badge(onuStateTone(stateTxt), stateTxt, false)),
					E('td', { 'class': 'zont-mono' }, rxTxt),
					E('td', { 'class': 'zont-mono' }, txTxt),
					E('td', {}, api.badge(alarmLevelTone(healthTxt), healthTxt, false)),
					E('td', { 'class': 'zont-mono' }, uniCnt)
				]);
			}))
		])
	]);
}

function renderAlarmsTable(list) {
	if (!Array.isArray(list) || !list.length) {
		return E('div', { 'class': 'zont-empty' }, '当前无活跃光衰或链路告警，下联光路运行正常。');
	}

	return E('div', { 'class': 'zont-table-wrap' }, [
		E('table', { 'class': 'zont-table' }, [
			E('thead', {}, [
				E('tr', {}, [
					E('th', {}, '时间'),
					E('th', {}, '光猫编号 / 序列号'),
					E('th', {}, '告警类型'),
					E('th', {}, '级别'),
					E('th', {}, '状态'),
					E('th', {}, '说明')
				])
			]),
			E('tbody', {}, list.map(function(item) {
				var timeTxt = fmtAlarmTime(item ? item['时间戳秒'] : null);
				var onuId = (item && item['从光猫编号'] != null) ? ('#' + item['从光猫编号']) : '';
				var sn = (item && item['序列号']) ? String(item['序列号']) : '';
				var targetTxt = (onuId && sn) ? (onuId + ' · ' + sn) : (onuId || sn || '-');
				var kindTxt = (item && item['类型']) ? String(item['类型']) : '链路告警';
				var levelTxt = (item && item['级别']) ? String(item['级别']) : '提示';
				var active = item ? api.flagOn(item['当前活跃']) : false;
				var descTxt = (item && item['描述']) ? String(item['描述']) : '-';

				return E('tr', {}, [
					E('td', { 'class': 'zont-mono' }, timeTxt),
					E('td', { 'class': 'zont-mono' }, targetTxt),
					E('td', {}, kindTxt),
					E('td', {}, api.badge(alarmLevelTone(levelTxt), levelTxt, false)),
					E('td', {}, api.badge(active ? 'err' : 'muted', active ? '活跃中' : '已恢复', false)),
					E('td', { 'style': 'white-space:normal; word-break:break-word;' }, descTxt)
				]);
			}))
		])
	]);
}

return view.extend({
	overview: null,
	loadError: null,
	busy: false,
	formState: null,
	refs: null,

	load: function() {
		var self = this;
		api.ensureCss();
		return callOltOverview().then(function(res) {
			self.loadError = null;
			return normalizeOverview(res);
		}).catch(function(err) {
			self.loadError = err && err.message ? err.message : String(err);
			return normalizeOverview(null);
		});
	},

	setBusy: function(flag) {
		this.busy = !!flag;
		var r = this.refs;
		if (!r)
			return;
		if (r.toggleBtn)
			r.toggleBtn.disabled = this.busy;
		if (r.applyBtn)
			r.applyBtn.disabled = this.busy;
		if (r.refreshBtn)
			r.refreshBtn.disabled = this.busy;
		if (r.discoverBtn)
			r.discoverBtn.disabled = this.busy || !(this.overview && this.overview.running);
	},

	refreshOverview: function(syncForm) {
		var self = this;
		this.setBusy(true);
		return callOltOverview().then(function(res) {
			self.loadError = null;
			self.overview = normalizeOverview(res);
			if (syncForm !== false) {
				self.formState = {
					enabled: self.overview.config.enabled,
					mode: self.overview.config.mode,
					policy_mode: self.overview.config.policy_mode
				};
			}
			self.patchDom();
		}).catch(function(err) {
			self.loadError = err && err.message ? err.message : String(err);
			self.patchDom();
			api.notify('error', '刷新下联光口状态失败：' + self.loadError);
		}).then(function() {
			self.setBusy(false);
		});
	},

	applySettings: function(enabledOverride) {
		var self = this;
		var nextEnabled = (enabledOverride === 0 || enabledOverride === 1)
			? enabledOverride
			: (this.formState && this.formState.enabled ? 1 : 0);
		var nextMode = (this.formState && this.formState.mode) ? this.formState.mode : 'gpon';
		var nextPolicy = (this.formState && this.formState.policy_mode === 'surveillance')
			? 'surveillance' : 'transparent';

		this.setBusy(true);
		return callOltApply(nextEnabled, nextMode, nextPolicy).then(function(res) {
			if (!res || res.ok !== true)
				throw new Error((res && res.error) ? String(res.error) : '保存并应用下联光口配置失败');
			var msg;
			if (nextEnabled === 0)
				msg = '下联光口已停止并安全关闭激光，当前零后台进程占用。';
			else if (enabledOverride === 1)
				msg = '下联光口已开启（' + modeText(nextMode) + ' · ' + (nextPolicy === 'surveillance' ? '监控客户端隔离' : '通用透明桥接') + '）。';
			else
				msg = '下联光口配置已保存并应用生效。';
			api.notify('info', msg);
			return self.refreshOverview(true);
		}).catch(function(err) {
			api.notify('error', (err && err.message) ? err.message : String(err));
			self.setBusy(false);
		});
	},

	runDiscover: function() {
		var self = this;
		if (!this.overview || !this.overview.running) {
			api.notify('warning', '请先开启下联光口服务后再扫描下挂光猫。');
			return Promise.resolve();
		}
		var mode = (this.formState && this.formState.mode) ? this.formState.mode : this.overview.config.mode;
		this.setBusy(true);
		return callOltDiscover(mode).then(function(res) {
			if (!res || res.ok !== true)
				throw new Error((res && res.error) ? String(res.error) : '扫描下挂光猫失败');
			var detail = (res.result && typeof res.result === 'object') ? res.result : {};
			var found = detail['新发现从光猫数'] != null ? Number(detail['新发现从光猫数']) : null;
			var online = detail['当前在线从光猫数'] != null ? Number(detail['当前在线从光猫数']) : null;
			var note = '已完成一轮下挂光猫扫描';
			if (found !== null && isFinite(found))
				note += '，新发现 ' + found + ' 台';
			if (online !== null && isFinite(online))
				note += '，当前在线 ' + online + ' 台';
			api.notify('info', note + '。');
			return self.refreshOverview(false);
		}).catch(function(err) {
			api.notify('error', '扫描下挂光猫失败：' + ((err && err.message) ? err.message : String(err)));
			self.setBusy(false);
		});
	},

	syncPolicyCards: function() {
		var r = this.refs;
		if (!r || !r.policyCards)
			return;
		var activePolicy = (this.formState && this.formState.policy_mode) ? this.formState.policy_mode : 'transparent';
		for (var i = 0; i < r.policyCards.length; i++) {
			var card = r.policyCards[i];
			var isAct = card.policyValue === activePolicy;
			card.el.className = 'zont-mode-card ont_olt_policy_card' + (isAct ? ' is-active' : '');
			card.el.setAttribute('aria-checked', isAct ? 'true' : 'false');
		}
	},

	patchDom: function() {
		var r = this.refs;
		if (!r)
			return;

		var ov = this.overview || normalizeOverview(null);
		var diag = ov.diag;
		var st = ov.status;
		var running = ov.running;

		if (r.errBanner) {
			if (this.loadError) {
				r.errBanner.style.display = '';
				setText(r.errBanner, '下联光口状态读取异常：' + this.loadError);
			} else {
				r.errBanner.style.display = 'none';
			}
		}

		/* Header badges */
		setBadge(r.hdrRunBadge, running ? 'ok' : 'muted', running ? '服务运行中' : '已停止 · 零常驻进程');

		var laserOn = diag && api.flagOn(diag['激光已开启']);
		var laserKnown = !!(diag && diag['激光已开启'] != null);
		var stLaserOn = st && api.flagOn(st['下行激光已开启']);
		if (laserKnown)
			setBadge(r.hdrLaserBadge, laserOn ? 'ok' : 'info', laserOn ? '激光已开启' : '激光已关闭');
		else if (st && st['下行激光已开启'] != null)
			setBadge(r.hdrLaserBadge, stLaserOn ? 'ok' : 'info', stLaserOn ? '激光已开启' : '激光已关闭');
		else
			setBadge(r.hdrLaserBadge, 'muted', '激光未检测');

		/* Card 1: Control & Mode */
		setBadge(r.ctrlStateBadge, running ? 'ok' : 'muted', running ? '运行中' : '已停止');
		if (r.statusBar)
			r.statusBar.className = 'ont_olt_status_bar' + (running ? ' is-running' : '');

		if (running) {
			setText(r.statusTitle, '下联光口服务运行中');
			setText(r.statusDesc, '当前制式：' + modeText(ov.config.mode) + ' · ' +
				(ov.config.policy_mode === 'surveillance' ? '监控客户端隔离模式' : '通用透明桥接模式') +
				'。停止服务时会自动调用安全关光并清理后台进程。');
			setText(r.toggleBtn, '停止下联光口');
			r.toggleBtn.className = 'cbi-button cbi-button-negative';
			r.toggleBtn.setAttribute('data-action', 'stop');
		} else {
			setText(r.statusTitle, '下联光口服务已停止');
			setText(r.statusDesc, '已停止，零后台进程占用。需要使用下联光口接入旧光猫或监控光终端时，可点击右侧按钮一键开启。');
			setText(r.toggleBtn, '开启下联光口');
			r.toggleBtn.className = 'cbi-button cbi-button-action';
			r.toggleBtn.setAttribute('data-action', 'start');
		}

		if (r.modeSelect && this.formState) {
			if (this.formState.mode === 'gpon-sym' && !r.gponSymOpt) {
				r.gponSymOpt = E('option', { 'value': 'gpon-sym' }, OLT_MODE_LABELS['gpon-sym']);
				r.modeSelect.appendChild(r.gponSymOpt);
			}
			r.modeSelect.value = this.formState.mode;
		}
		this.syncPolicyCards();

		var isoLabel = '未检测到下联接口';
		if (ov.sysfs.clientIsolate === true)
			isoLabel = '已开启（客户端隔离）';
		else if (ov.sysfs.clientIsolate === false)
			isoLabel = '已关闭（透明互通）';
		setText(r.savedModeVal, modeText(ov.config.mode));
		setText(r.kernelIsoVal, isoLabel);
		setText(r.dataSourceVal, ov.source === 'snapshot' ? '运行态快照（按需读取）' : (ov.source === 'on-demand' ? '按需单次查询' : '硬件未就绪'));

		if (r.discoverBtn) {
			r.discoverBtn.disabled = this.busy || !running;
			r.discoverBtn.title = running ? '向未注册的下挂光猫发起一轮发现扫描' : '请先开启下联光口服务后再扫描';
		}

		/* Card 2: UX3326 Optical Module Telemetry */
		var hwReady = !!(diag && api.flagOn(diag['硬件就绪']));
		var powerResetAlarm = !!(diag && api.flagOn(diag['掉电复位告警']));
		var attenLevel = (diag && diag['光衰告警级别']) ? String(diag['光衰告警级别']) : '未知';
		var moduleModel = (diag && diag['光模块型号']) ? String(diag['光模块型号']) : 'UX3326S';

		setBadge(r.optLaserBadge,
			laserKnown ? (laserOn ? 'ok' : 'info') : 'muted',
			laserKnown ? (laserOn ? '激光已开启' : '激光已关闭') : '激光状态未知');
		setBadge(r.optAlarmBadge, alarmLevelTone(attenLevel), '光衰状态：' + attenLevel);
		if (r.optResetBadge) {
			r.optResetBadge.style.display = powerResetAlarm ? '' : 'none';
		}

		if (r.optNotice) {
			if (!diag || !hwReady) {
				r.optNotice.style.display = '';
				r.optNotice.className = 'ont_olt_notice' + (ov.hwError ? ' is-warn' : '');
				setText(r.optNotice, ov.hwError
					? ('未检测到下联光口硬件或当前未启用（' + ov.hwError + '）。')
					: '未检测到下联光口硬件或当前未启用，开启下联光口并接入兼容硬件后可按需读取光模块实时指标。');
			} else if (powerResetAlarm) {
				r.optNotice.style.display = '';
				r.optNotice.className = 'ont_olt_notice is-err';
				setText(r.optNotice, '检测到下联光模块发生掉电复位告警，建议检查供电状态并重新保存应用以重新初始化光模块。');
			} else {
				r.optNotice.style.display = 'none';
			}
		}

		var txStr = fmtMetric(diag ? diag['发射光功率dBm'] : null, 2, 'dBm');
		var tempStr = fmtMetric(diag ? diag['模块温度C'] : null, 1, '°C');
		var biasStr = fmtMetric(diag ? diag['偏置电流mA'] : null, 2, 'mA');
		var vccStr = fmtMetric(diag ? diag['供电电压V'] : null, 2, 'V');

		setText(r.kpiTxVal, txStr);
		setText(r.kpiTxSub, laserKnown ? (laserOn ? '下行激光发射中' : '激光已安全关闭') : '等待光模块读数');
		setText(r.kpiTempVal, tempStr);
		setText(r.kpiTempSub, hwReady ? '正常范围 0 ~ 70 °C' : '未读取');
		setText(r.kpiBiasVal, biasStr);
		setText(r.kpiBiasSub, hwReady ? '激光器实时偏置电流' : '未读取');
		setText(r.kpiVccVal, vccStr);
		setText(r.kpiVccSub, hwReady ? '标称 3.30 V 供电' : '未读取');

		setBadge(r.chipModel, hwReady ? 'info' : 'muted', '光模块：' + moduleModel);
		setBadge(r.chipReady, hwReady ? 'ok' : 'muted', '硬件：' + (hwReady ? '已就绪' : '未就绪'));
		setBadge(r.chipGpio6,
			(diag && diag['gpio6已释放'] != null) ? (api.flagOn(diag['gpio6已释放']) ? 'ok' : 'info') : 'muted',
			'复位引脚：' + ((diag && diag['gpio6已释放'] != null) ? (api.flagOn(diag['gpio6已释放']) ? '已释放' : '复位关光') : '未知'));
		setBadge(r.chipInit,
			(diag && diag['初始化校验通过'] != null) ? (api.flagOn(diag['初始化校验通过']) ? 'ok' : 'warn') : 'muted',
			'初始化校验：' + ((diag && diag['初始化校验通过'] != null) ? (api.flagOn(diag['初始化校验通过']) ? '已通过' : '未通过') : '未知'));
		setBadge(r.chipCalib,
			(diag && diag['标定已加载'] != null) ? (api.flagOn(diag['标定已加载']) ? 'ok' : 'warn') : 'muted',
			'出厂标定：' + ((diag && diag['标定已加载'] != null) ? (api.flagOn(diag['标定已加载']) ? '已加载' : '未加载') : '未知'));
		setBadge(r.chipReset,
			powerResetAlarm ? 'err' : (hwReady ? 'ok' : 'muted'),
			powerResetAlarm ? '掉电复位告警' : '供电状态正常');

		/* Card 3: Online ONUs Table */
		var onlineCount = (st && st['在线从光猫数'] != null && isFinite(Number(st['在线从光猫数'])))
			? Number(st['在线从光猫数']) : ov.onuList.length;
		var totalCount = (st && st['已登记从光猫总数'] != null && isFinite(Number(st['已登记从光猫总数'])))
			? Number(st['已登记从光猫总数']) : ov.onuList.length;
		setBadge(r.onuCountBadge, onlineCount > 0 ? 'ok' : 'muted', '在线 ' + onlineCount + ' / 总计 ' + totalCount + ' 台');
		if (r.onuTableWrap)
			dom.content(r.onuTableWrap, renderOnusTable(ov.onuList, running));

		/* Card 4: Optical Alarms & Isolation Drop Counter */
		var activeAlarms = 0;
		for (var a = 0; a < ov.alarmList.length; a++) {
			if (ov.alarmList[a] && api.flagOn(ov.alarmList[a]['当前活跃']))
				activeAlarms++;
		}
		if (!ov.alarmList.length && st && st['当前活跃告警数'] != null && isFinite(Number(st['当前活跃告警数'])))
			activeAlarms = Number(st['当前活跃告警数']);

		var dropCount = ov.sysfs.isolateDrops;
		setBadge(r.alarmCountBadge, activeAlarms > 0 ? 'err' : 'ok', activeAlarms > 0 ? (activeAlarms + ' 条活跃告警') : '0 条活跃告警');
		setBadge(r.isolateDropsBadge,
			(ov.sysfs.clientIsolate === true || dropCount > 0) ? 'info' : 'muted',
			'已拦截横向帧：' + api.fmtNum(dropCount));

		setText(r.isoPolicySummary, policyText(ov.config.policy_mode));
		setText(r.isoDropsSummary, api.fmtNum(dropCount) + ' 帧' +
			(ov.sysfs.present ? ('（发送拦截 ' + api.fmtNum(ov.sysfs.txDrops) + ' / 接收拦截 ' + api.fmtNum(ov.sysfs.rxDrops) + '）') : ''));

		if (r.alarmTableWrap)
			dom.content(r.alarmTableWrap, renderAlarmsTable(ov.alarmList));
	},

	render: function(initialData) {
		var self = this;
		this.overview = normalizeOverview(initialData);
		this.formState = {
			enabled: this.overview.config.enabled,
			mode: this.overview.config.mode,
			policy_mode: this.overview.config.policy_mode
		};

		var r = { policyCards: [] };
		this.refs = r;

		r.hdrRunBadge = makeBadgeRef('muted', '已停止 · 零常驻进程');
		r.hdrLaserBadge = makeBadgeRef('muted', '激光未检测');
		r.errBanner = E('div', { 'class': 'alert-message error', 'style': 'display:none;' }, '');

		var headerEl = E('div', { 'class': 'zont-header' }, [
			E('div', { 'class': 'zont-header-left' }, [
				E('div', { 'class': 'zont-header-icon' }, [ api.svgIcon('layers', 20) ]),
				E('div', {}, [
					E('h2', { 'class': 'zont-header-title' }, '下联光口（Mini-OLT）'),
					E('div', { 'class': 'zont-header-sub' },
						'通过下联光口连接旧光猫或室外监控光终端，按需启用，默认零后台进程占用。')
				])
			]),
			E('div', { 'class': 'zont-header-right' }, [
				r.hdrRunBadge,
				r.hdrLaserBadge
			])
		]);

		/* Card 1: 下联光口开关与基础模式 */
		r.ctrlStateBadge = makeBadgeRef('muted', '已停止');
		r.statusTitle = E('div', { 'class': 'ont_olt_status_title' }, '下联光口服务已停止');
		r.statusDesc = E('div', { 'class': 'ont_olt_status_desc' }, '已停止，零后台进程占用。');
		r.toggleBtn = E('button', {
			'type': 'button',
			'class': 'cbi-button cbi-button-action',
			'data-action': 'start',
			'click': function() {
				var targetEnabled = (self.overview && self.overview.running) ? 0 : 1;
				self.applySettings(targetEnabled);
			}
		}, '开启下联光口');

		r.statusBar = E('div', { 'class': 'ont_olt_status_bar' }, [
			E('div', { 'class': 'ont_olt_status_meta' }, [
				r.statusTitle,
				r.statusDesc
			]),
			r.toggleBtn
		]);

		r.modeSelect = E('select', {
			'class': 'ont_olt_select',
			'data-field': 'mode',
			'aria-label': '下联制式',
			'change': function(ev) {
				self.formState.mode = ev.currentTarget.value || 'gpon';
			}
		}, OLT_MODE_OPTIONS.map(function(opt) {
			return E('option', { 'value': opt.value }, opt.label);
		}));

		var policyCardEls = OLT_POLICIES.map(function(item) {
			var cardEl = E('button', {
				'type': 'button',
				'role': 'radio',
				'aria-checked': 'false',
				'class': 'zont-mode-card ont_olt_policy_card',
				'data-policy': item.value,
				'click': function() {
					self.formState.policy_mode = item.value;
					self.syncPolicyCards();
				}
			}, [
				E('div', { 'class': 'zont-mode-title' }, [
					E('span', { 'class': 'ont_olt_policy_head' }, [
						E('span', { 'class': 'ont_olt_radio' }),
						E('span', {}, item.title)
					]),
					E('span', { 'class': 'zont-spec-tag' }, item.tag)
				]),
				E('div', { 'class': 'zont-mode-desc' }, item.desc)
			]);
			r.policyCards.push({ policyValue: item.value, el: cardEl });
			return cardEl;
		});

		r.savedModeVal = E('strong', { 'class': 'zont-mono' }, '-');
		r.kernelIsoVal = E('strong', {}, '-');
		r.dataSourceVal = E('strong', {}, '-');

		r.applyBtn = E('button', {
			'type': 'button',
			'class': 'cbi-button cbi-button-apply',
			'data-action': 'apply',
			'click': function() {
				self.applySettings(null);
			}
		}, '保存并应用');

		r.refreshBtn = E('button', {
			'type': 'button',
			'class': 'cbi-button cbi-button-neutral',
			'data-action': 'refresh',
			'click': function() {
				self.refreshOverview(true);
			}
		}, '刷新状态');

		r.discoverBtn = E('button', {
			'type': 'button',
			'class': 'cbi-button cbi-button-neutral',
			'data-action': 'discover',
			'click': function() {
				self.runDiscover();
			}
		}, '扫描下挂光猫');

		var controlCard = E('div', { 'class': 'zont-card ont_olt_card_control' }, [
			E('div', { 'class': 'zont-card-head' }, [
				E('div', { 'class': 'zont-card-head-left' }, [
					E('h3', { 'class': 'zont-card-title' }, [
						api.svgIcon('sliders', 18),
						E('span', {}, '下联光口开关与基础模式')
					])
				]),
				E('div', { 'class': 'zont-card-head-right' }, [ r.ctrlStateBadge ])
			]),
			r.statusBar,
			E('div', { 'class': 'ont_olt_form_row' }, [
				E('div', { 'class': 'ont_olt_field_label' }, '下联 PON 制式'),
				E('div', {}, [
					r.modeSelect,
					E('div', { 'class': 'ont_olt_field_hint' }, '按所接入的下挂光猫类型选择对应制式，常见家用旧光猫一般选择 GPON 2.5G/1.25G。')
				])
			]),
			E('div', { 'class': 'ont_olt_section_label' }, '组网隔离模式'),
			E('div', { 'class': 'ont_olt_policy_grid', 'role': 'radiogroup', 'aria-label': '组网隔离模式' }, policyCardEls),
			E('div', { 'class': 'zont-context-bar' }, [
				E('span', {}, [ '当前已存制式：', r.savedModeVal ]),
				E('span', {}, [ '底层隔离开关：', r.kernelIsoVal ]),
				E('span', {}, [ '数据来源：', r.dataSourceVal ])
			]),
			E('div', { 'class': 'ont_olt_actions' }, [
				r.applyBtn,
				r.refreshBtn,
				r.discoverBtn
			])
		]);

		/* Card 2: 下联光模块实时指标（UX3326） */
		r.optLaserBadge = makeBadgeRef('muted', '激光状态未知');
		r.optAlarmBadge = makeBadgeRef('muted', '光衰状态：未知');
		r.optResetBadge = makeBadgeRef('err', '掉电复位告警');
		r.optResetBadge.style.display = 'none';
		r.optNotice = E('div', { 'class': 'ont_olt_notice', 'style': 'display:none;' }, '');

		r.kpiTxVal = E('div', { 'class': 'zont-kpi-val' }, '-- dBm');
		r.kpiTxSub = E('div', { 'class': 'zont-kpi-sub' }, '等待光模块读数');
		r.kpiTempVal = E('div', { 'class': 'zont-kpi-val' }, '-- °C');
		r.kpiTempSub = E('div', { 'class': 'zont-kpi-sub' }, '未读取');
		r.kpiBiasVal = E('div', { 'class': 'zont-kpi-val' }, '-- mA');
		r.kpiBiasSub = E('div', { 'class': 'zont-kpi-sub' }, '未读取');
		r.kpiVccVal = E('div', { 'class': 'zont-kpi-val' }, '-- V');
		r.kpiVccSub = E('div', { 'class': 'zont-kpi-sub' }, '未读取');

		r.chipModel = makeBadgeRef('muted', '光模块：UX3326S', false);
		r.chipReady = makeBadgeRef('muted', '硬件：未就绪', false);
		r.chipGpio6 = makeBadgeRef('muted', '复位引脚：未知', false);
		r.chipInit = makeBadgeRef('muted', '初始化校验：未知', false);
		r.chipCalib = makeBadgeRef('muted', '出厂标定：未知', false);
		r.chipReset = makeBadgeRef('muted', '供电状态正常', false);

		var opticCard = E('div', { 'class': 'zont-card ont_olt_card_optic' }, [
			E('div', { 'class': 'zont-card-head' }, [
				E('div', { 'class': 'zont-card-head-left' }, [
					E('h3', { 'class': 'zont-card-title' }, [
						api.svgIcon('laser', 18),
						E('span', {}, '下联光模块实时指标（UX3326）')
					])
				]),
				E('div', { 'class': 'zont-card-head-right' }, [
					r.optLaserBadge,
					r.optAlarmBadge,
					r.optResetBadge
				])
			]),
			E('p', { 'class': 'zont-card-sub' }, '打开本页或点击「刷新状态」时按需读取下联光模块发射功率、温度、偏置电流与供电电压。'),
			r.optNotice,
			E('div', { 'class': 'zont-kpi-grid' }, [
				E('div', { 'class': 'zont-kpi' }, [
					E('div', { 'class': 'zont-kpi-label' }, '发射光功率'),
					r.kpiTxVal,
					r.kpiTxSub
				]),
				E('div', { 'class': 'zont-kpi' }, [
					E('div', { 'class': 'zont-kpi-label' }, '模块温度'),
					r.kpiTempVal,
					r.kpiTempSub
				]),
				E('div', { 'class': 'zont-kpi' }, [
					E('div', { 'class': 'zont-kpi-label' }, '激光偏置电流'),
					r.kpiBiasVal,
					r.kpiBiasSub
				]),
				E('div', { 'class': 'zont-kpi' }, [
					E('div', { 'class': 'zont-kpi-label' }, '供电电压'),
					r.kpiVccVal,
					r.kpiVccSub
				])
			]),
			E('div', { 'class': 'zont-chip-row', 'style': 'margin-bottom:0;' }, [
				r.chipModel,
				r.chipReady,
				r.chipGpio6,
				r.chipInit,
				r.chipCalib,
				r.chipReset
			])
		]);

		/* Card 3: 在线下挂光猫清单 */
		r.onuCountBadge = makeBadgeRef('muted', '在线 0 / 总计 0 台');
		r.onuTableWrap = E('div', {});

		var onusCard = E('div', { 'class': 'zont-card ont_olt_card_onus' }, [
			E('div', { 'class': 'zont-card-head' }, [
				E('div', { 'class': 'zont-card-head-left' }, [
					E('h3', { 'class': 'zont-card-title' }, [
						api.svgIcon('network', 18),
						E('span', {}, '在线下挂光猫清单')
					])
				]),
				E('div', { 'class': 'zont-card-head-right' }, [ r.onuCountBadge ])
			]),
			E('p', { 'class': 'zont-card-sub' }, '免厂商白名单即插即用，展示已登记并在线的下挂光猫编号、序列号、收发光功率与桥接网口情况。'),
			r.onuTableWrap
		]);

		/* Card 4: 光衰与链路告警 */
		r.alarmCountBadge = makeBadgeRef('ok', '0 条活跃告警');
		r.isolateDropsBadge = makeBadgeRef('muted', '已拦截横向帧：0');
		r.isoPolicySummary = E('strong', {}, '-');
		r.isoDropsSummary = E('strong', { 'class': 'zont-mono' }, '0 帧');
		r.alarmTableWrap = E('div', {});

		var alarmsCard = E('div', { 'class': 'zont-card ont_olt_card_alarms' }, [
			E('div', { 'class': 'zont-card-head' }, [
				E('div', { 'class': 'zont-card-head-left' }, [
					E('h3', { 'class': 'zont-card-title' }, [
						api.svgIcon('shield', 18),
						E('span', {}, '光衰与链路告警')
					])
				]),
				E('div', { 'class': 'zont-card-head-right' }, [
					r.alarmCountBadge,
					r.isolateDropsBadge
				])
			]),
			E('div', { 'class': 'zont-context-bar', 'style': 'margin-bottom:14px;' }, [
				E('span', {}, [ '当前隔离策略：', r.isoPolicySummary ]),
				E('span', {}, [ '已拦截横向互访帧数：', r.isoDropsSummary ])
			]),
			r.alarmTableWrap
		]);

		this.patchDom();

		return E('div', { 'class': 'zont-page ont_olt_page' }, [
			headerEl,
			r.errBanner,
			controlCard,
			opticCard,
			onusCard,
			alarmsCard
		]);
	},

	handleSave: null,
	handleSaveApply: null,
	handleReset: null
});
