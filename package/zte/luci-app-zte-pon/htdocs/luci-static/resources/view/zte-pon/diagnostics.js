'use strict';
'require view';
'require dom';
'require ui';
'require zte-pon.api as api';

function parseEvents(raw) {
	var parsed = api.parseJsonSafe(raw, null);
	if (Array.isArray(parsed))
		return parsed;
	if (parsed && Array.isArray(parsed.events))
		return parsed.events;
	var lines = String(raw || '').split(/\r?\n/).filter(function(l) { return l.trim().length > 0; });
	return lines.map(function(l, idx) {
		return { sequence: idx + 1, kind: 'log', message: l };
	});
}

function fmtEventTime(ev) {
	var tsMs = (ev.timestamp_ms !== undefined) ? Number(ev.timestamp_ms) : Number(ev.ts_ms || ev.ts);
	if (!isFinite(tsMs) || tsMs <= 0)
		return '-';
	if (tsMs >= 1e12) {
		var d = new Date(tsMs);
		return String(d.getHours()).padStart(2, '0') + ':' +
			String(d.getMinutes()).padStart(2, '0') + ':' +
			String(d.getSeconds()).padStart(2, '0');
	}
	return (tsMs / 1000).toFixed(1) + 's';
}

function formatEventsText(list) {
	if (!Array.isArray(list) || !list.length)
		return '暂无 zte-pond 运行事件记录。';
	return list.slice(-80).reverse().map(function(ev) {
		var seq = (ev.sequence !== undefined) ? ('#' + ev.sequence) : (ev.seq !== undefined ? ('#' + ev.seq) : '');
		var ts = fmtEventTime(ev);
		if (ts === '-') ts = '';
		var kind = ev.kind || ev.type || ev.event || 'event';
		var detail = ev.message || ev.detail || ev.msg || '';
		return [seq, ts, '[' + kind + ']', detail].filter(Boolean).join(' ');
	}).join('\n');
}

function eventTone(kind) {
	var k = String(kind || '').toLowerCase();
	if (/err|fail|alarm|los|stop|crash|warn/.test(k)) return 'err';
	if (/auth|sec|mic|key|mib|flow|vlan|ready/.test(k)) return 'ok';
	if (/link|state|o5|pon|rang/.test(k)) return 'info';
	return 'muted';
}

function matchEventFilter(ev, filterKey, query) {
	var kind = String(ev.kind || ev.type || ev.event || '').toLowerCase();
	var detail = String(ev.message || ev.detail || ev.msg || '').toLowerCase();
	if (filterKey === 'link' && !/link|state|o5|pon|rang|los/.test(kind + ' ' + detail))
		return false;
	if (filterKey === 'proto' && !/omci|oam|auth|loid|mib|vlan|gem|sec/.test(kind + ' ' + detail))
		return false;
	if (filterKey === 'err' && !/err|fail|warn|alarm|los|stall|drop/.test(kind + ' ' + detail))
		return false;
	if (query) {
		var hay = ('#' + (ev.sequence != null ? ev.sequence : (ev.seq || '')) + ' ' + kind + ' ' + detail);
		if (hay.indexOf(query) === -1)
			return false;
	}
	return true;
}

function copyText(text) {
	if (navigator.clipboard && navigator.clipboard.writeText)
		return navigator.clipboard.writeText(text);
	return new Promise(function(resolve, reject) {
		var ta = document.createElement('textarea');
		ta.value = text;
		ta.setAttribute('readonly', 'readonly');
		ta.style.position = 'fixed';
		ta.style.opacity = '0';
		document.body.appendChild(ta);
		ta.select();
		try {
			var ok = document.execCommand('copy');
			document.body.removeChild(ta);
			if (ok) resolve(); else reject(new Error('复制失败'));
		} catch (e) {
			document.body.removeChild(ta);
			reject(e);
		}
	});
}

function kvRow(label, value) {
	return E('div', { 'class': 'zont-kv-row' }, [
		E('span', { 'class': 'zont-kv-k' }, label),
		E('span', { 'class': 'zont-kv-v zont-mono' }, (value !== null && value !== undefined && value !== '') ? String(value) : '-')
	]);
}

function actionRow(title, desc, btnEl) {
	return E('div', { 'class': 'zont-action-item' }, [
		E('div', {}, [
			E('div', { 'class': 'zont-action-title' }, title),
			E('div', { 'class': 'zont-action-desc' }, desc)
		]),
		btnEl
	]);
}

function matchOmciFilter(frame, filterKey, query) {
	var cid = Number(frame.class_id);
	if (filterKey === 'err' && !(frame.mic_ok === false || Number(frame.result) > 0))
		return false;
	if (filterKey === 'sec' && !(cid === 332 || cid === 131))
		return false;
	if (filterKey === 'flow' && [84, 171, 262, 266, 268, 272, 277, 281, 309].indexOf(cid) === -1)
		return false;
	if (query) {
		var hay = (
			String(frame.dir || '') + ' ' +
			String(frame.action_name || frame.action || '') + ' ' +
			String(frame.me_name || '') + ' ' +
			String(frame.class_id != null ? frame.class_id : '') + ' ' +
			String(frame.hex || '')
		).toLowerCase();
		if (hay.indexOf(query) === -1)
			return false;
	}
	return true;
}

return view.extend({
	outputEl: null,
	omciWrapEl: null,
	omciHexEl: null,
	eventsWrapEl: null,
	consoleWrapEl: null,
	omciData: null,
	omciFilter: 'all',
	omciQuery: '',
	selectedOmciIdx: null,
	eventsList: null,
	eventFilter: 'all',
	eventQuery: '',
	eventRawMode: false,
	activeMode: 'events',
	filterChipEls: null,
	eventChipEls: null,
	loadError: null,

	load: function() {
		var self = this;
		api.ensureCss();
		return Promise.all([
			api.pollTelemetry(null, true).then(function(st) {
				self.loadError = null;
				return st || {};
			}).catch(function(err) {
				self.loadError = err && err.message ? err.message : String(err);
				return {};
			}),
			api.execMgr('events').catch(function() { return '运行事件读取失败，服务可能未启动。'; }),
			(typeof api.execMiniOltStatus === 'function')
				? api.execMiniOltStatus().catch(function() { return null; })
				: Promise.resolve(null)
		]);
	},

	runAction: function(btn, cmd, label) {
		btn.disabled = true;
		return api.runAction(cmd).then(function() {
			api.notify('info', cmd === 'stop' ? '驱动已接受停用请求，物理发光状态未确认。' : label + ' 请求已处理，请刷新概览核对运行状态。');
		}).catch(function(err) {
			api.notify('error', label + ' 失败：' + (err && err.message ? err.message : String(err)));
		}).then(function() {
			btn.disabled = false;
		});
	},

	runMiniOltAction: function(btn, subcmd, label) {
		btn.disabled = true;
		return api.runMiniOltAction(subcmd).then(function() {
			api.notify('info', label + ' 已执行完成，请刷新页面核对 1490nm 激光与 Mini-OLT 运行状态。');
		}).catch(function(err) {
			api.notify('error', label + ' 失败：' + (err && err.message ? err.message : String(err)));
		}).then(function() {
			btn.disabled = false;
		});
	},

	runBackupDownload: function(btn, cmd, filename, label) {
		btn.disabled = true;
		return api.execMgrJson(cmd).then(function(res) {
			if (!res || res.ok !== true || res.path !== '/tmp/' + filename)
				throw new Error('备份回执或文件路径异常');
			var dlName = (res.filename && String(res.filename).trim()) ? String(res.filename).trim() : filename;
			return api.downloadTmpFile(res.path, dlName).then(function() {
				api.notify('info', label + ' 已生成并开始下载。');
			});
		}).catch(function(err) {
			api.notify('error', label + ' 失败：' + (err && err.message ? err.message : String(err)));
		}).then(function() {
			btn.disabled = false;
		});
	},

	renderEventsTable: function() {
		if (!this.eventsWrapEl) return;
		var list = Array.isArray(this.eventsList) ? this.eventsList.slice(-80).reverse() : [];
		var q = String(this.eventQuery || '').trim().toLowerCase();
		var filtered = list.filter(function(ev) {
			return matchEventFilter(ev, this.eventFilter, q);
		}, this);

		if (!filtered.length) {
			dom.content(this.eventsWrapEl, E('div', { 'class': 'zont-empty' },
				list.length ? '当前筛选条件下无匹配运行事件。' : '暂无 zte-pond 运行事件记录。'));
			return;
		}

		dom.content(this.eventsWrapEl, E('table', { 'class': 'zont-table' }, [
			E('thead', {}, [
				E('tr', {}, [
					E('th', {}, '序号'),
					E('th', {}, '时间'),
					E('th', {}, '事件类型'),
					E('th', {}, '运行详情')
				])
			]),
			E('tbody', {}, filtered.map(function(ev, idx) {
				var seq = (ev.sequence !== undefined) ? ('#' + ev.sequence) : (ev.seq !== undefined ? ('#' + ev.seq) : ('#' + (idx + 1)));
				var kind = ev.kind || ev.type || ev.event || 'event';
				var detail = ev.message || ev.detail || ev.msg || '-';
				return E('tr', {}, [
					E('td', { 'class': 'zont-mono' }, seq),
					E('td', { 'class': 'zont-mono' }, fmtEventTime(ev)),
					E('td', {}, api.badge(eventTone(kind), kind, false)),
					E('td', { 'class': 'zont-mono', 'style': 'white-space:normal; word-break:break-word;' }, String(detail))
				]);
			}))
		]));
	},

	renderOmciTable: function() {
		var self = this;
		if (!this.omciWrapEl) return;
		var d = this.omciData || {};
		var frames = Array.isArray(d.frames) ? d.frames : [];
		var q = String(this.omciQuery || '').trim().toLowerCase();
		var filtered = frames.filter(function(f) { return matchOmciFilter(f, self.omciFilter, q); });

		if (this.omciHexEl)
			this.omciHexEl.style.display = 'none';

		if (!filtered.length) {
			dom.content(this.omciWrapEl, E('div', { 'class': 'zont-empty' },
				frames.length ? '当前筛选条件下无匹配报文。' : '内核环形缓冲区暂无报文记录。'));
			return;
		}

		var rows = filtered.map(function(f, idx) {
			var ts = isFinite(Number(f.mono_ns)) ? (Number(f.mono_ns) / 1e9).toFixed(3) + 's' : '-';
			var dir = String(f.dir || '-').toUpperCase();
			var tci = isFinite(Number(f.tci)) ? ('0x' + Number(f.tci).toString(16).padStart(4, '0')) : '-';
			var eid = isFinite(Number(f.entity_id)) ? ('0x' + Number(f.entity_id).toString(16).padStart(4, '0')) : '-';
			var act = (f.action_name || String(f.action || '-')) + (f.ak ? ' Resp' : '');
			var me = (f.me_name || 'ME') + ' (' + f.class_id + ')';
			var hexFull = String(f.hex || '');
			var hexShort = hexFull.length > 40 ? (hexFull.slice(0, 40) + '…') : (hexFull || '-');
			var selected = self.selectedOmciIdx === idx;

			return E('tr', {
				'class': 'is-clickable' + (selected ? ' is-selected' : ''),
				'click': function() {
					self.selectedOmciIdx = (self.selectedOmciIdx === idx) ? null : idx;
					self.renderOmciTable();
				}
			}, [
				E('td', {}, String(idx + 1)),
				E('td', {}, ts),
				E('td', {}, api.badge(dir === 'RX' ? 'info' : 'muted', dir, false)),
				E('td', {}, api.badge(f.mic_ok === false ? 'err' : 'muted', f.mic_ok === false ? 'FAIL' : (dir === 'RX' && f.mic_ok === true ? '未报错' : '-'), false)),
				E('td', {}, tci),
				E('td', {}, act),
				E('td', {}, me + ' : ' + eid),
				E('td', { 'title': hexFull }, hexShort)
			]);
		});

		dom.content(this.omciWrapEl, E('table', { 'class': 'zont-pkt-table' }, [
			E('thead', {}, [
				E('tr', {}, [
					E('th', {}, '#'),
					E('th', {}, '单调时钟'),
					E('th', {}, '方向'),
					E('th', {}, 'MIC'),
					E('th', {}, 'TCI'),
					E('th', {}, '动作'),
					E('th', {}, '管理实体 (Class : Entity)'),
					E('th', {}, 'PDU 载荷摘要（点击行展开完整 Hex）')
				])
			]),
			E('tbody', {}, rows)
		]));

		if (this.omciHexEl && this.selectedOmciIdx !== null && filtered[this.selectedOmciIdx]) {
			var sel = filtered[this.selectedOmciIdx];
			this.omciHexEl.style.display = '';
			dom.content(this.omciHexEl, [
				E('div', { 'style': 'margin-bottom:4px; font-weight:650;' },
					'选中帧 #' + (this.selectedOmciIdx + 1) + ' · ' + (sel.me_name || 'ME') + ' (' + sel.class_id + ') · ' + (sel.action_name || sel.action || '-')),
				E('div', {}, String(sel.hex || '(空载荷)'))
			]);
		}
	},

	renderMiniOltControlCard: function(fttr, cli) {
		var self = this;
		if (!fttr || !api.flagOn(fttr.present))
			return '';

		var oemReady = !!(cli && cli.oem_imported === true);

		var confirmModal = function(title, body, confirmLabel, btnCls, btn, subcmd) {
			ui.showModal(title, [
				E('p', {}, body),
				E('div', { 'class': 'button-row right' }, [
					E('button', { 'type': 'button', 'class': 'cbi-button cbi-button-neutral', 'click': ui.hideModal }, '取消'),
					' ',
					E('button', {
						'type': 'button',
						'class': 'cbi-button ' + btnCls,
						'click': function() { ui.hideModal(); self.runMiniOltAction(btn, subcmd, title); }
					}, confirmLabel)
				])
			], 'cbi-modal');
		};

		return E('div', { 'class': 'zont-card' }, [
			E('div', { 'class': 'zont-card-head' }, [
				E('div', { 'class': 'zont-card-head-left' }, [
					E('div', { 'class': 'zont-kicker' }, 'DOWNSTREAM FTTR MINI-OLT SAFETY CONTROL'),
					E('h3', { 'class': 'zont-card-title' }, [
						api.svgIcon('layers', 16),
						E('span', {}, '下联 FTTR (Mini-OLT) 校准与激光安全控制')
					])
				]),
				E('div', { 'class': 'zont-card-head-right' }, [
					api.pillCta('在概览查看光路与激光状态', L.url('admin', 'ont', 'status'))
				])
			]),
			E('div', { 'class': 'zont-grid-2', 'style': 'margin-bottom:0;' }, [
				E('div', {}, [
					actionRow('校准下联 UX3326S 光模块',
						'从只读 mtd3 分区加载原厂 LUT 校准表，全过程强制保持 1490nm tx_disable=1 关闭激光。',
						E('button', {
							'type': 'button',
							'class': 'cbi-button cbi-button-neutral',
							'click': function(ev) { self.runMiniOltAction(ev.currentTarget, 'calibrate', '下联光模块校准'); }
						}, '执行下联校准')),
					actionRow('启用下联 Mini-OLT 服务',
						oemReady
							? '持久化启用 zte-miniolt 并将 fttr0 动态桥接至 br-lan，启动 1490nm 下联激光。'
							: '需先通过 SSH 执行 zte-miniolt-ctl import-oem <目录> 导入原厂 ARM32hf 运行库。',
						E('button', {
							'type': 'button',
							'class': 'cbi-button cbi-button-action',
							'disabled': oemReady ? null : 'disabled',
							'click': function(ev) {
								confirmModal('启用下联 Mini-OLT 服务',
									'确认开启下联 FTTR Mini-OLT？该操作将使能 1490nm 下联激光并将 fttr0 加入 br-lan 网桥。请确保已连接光纤或防尘帽到位。',
									'确认启用', 'cbi-button-action', ev.currentTarget, 'enable');
							}
						}, '启用 Mini-OLT'))
				]),
				E('div', {}, [
					actionRow('停用下联 Mini-OLT 服务',
						'持久化关闭 zte-miniolt 服务、清空 fttr0 GEM 列表并强制拉高硬件 tx_disable=1。',
						E('button', {
							'type': 'button',
							'class': 'cbi-button cbi-button-neutral',
							'click': function(ev) {
								confirmModal('停用下联 Mini-OLT 服务',
									'停用后将断开所有下联从光猫并关闭 1490nm 下联激光，确认继续？',
									'确认停用', 'cbi-button-negative', ev.currentTarget, 'disable');
							}
						}, '停用 Mini-OLT')),
					actionRow('紧急关闭下联激光 (Laser-OFF)',
						'立即向 ZX279201 硬件寄存器写入 tx_disable=1，切断 1490nm 下联发光。',
						E('button', {
							'type': 'button',
							'class': 'cbi-button cbi-button-negative',
							'click': function(ev) {
								confirmModal('紧急关闭下联 1490nm 激光',
									'立即硬件关闭下联 1490nm 激光发射器 (tx_disable=1)，确认继续？',
									'立即关激光', 'cbi-button-negative', ev.currentTarget, 'laser-off');
							}
						}, '紧急关激光'))
				])
			])
		]);
	},

	render: function(res) {
		var self = this;
		var status = (res && res[0]) || {};
		var drv = status.driver || {};
		var fac = status.factory || {};
		var opt = status.optical || {};
		var fttr = status.fttr || {};
		var minioltCli = (res && res[2]) || null;
		this.eventsList = parseEvents(res && res[1]);
		var epon = api.isEpon(drv);
		var hasFttr = api.flagOn(fttr.present);

		var headerEl = E('div', { 'class': 'zont-header' }, [
			E('div', { 'class': 'zont-header-left' }, [
				E('div', { 'class': 'zont-header-icon' }, [ api.svgIcon('wrench', 20) ]),
				E('div', {}, [
					E('div', { 'class': 'zont-kicker' }, 'DIAGNOSTICS · PACKET ANALYZER & MINI-OLT OPS'),
					E('h2', { 'class': 'zont-header-title' }, '诊断维护与抓包分析'),
					E('div', { 'class': 'zont-header-sub' },
						'上联光路重注册与校准、原厂 MTD 分区备份、下联 Mini-OLT 安全控制、结构化事件流与报文分析。')
				])
			]),
			E('div', { 'class': 'zont-header-right' }, [
				api.pillCta('返回概览', L.url('admin', 'ont', 'status'), 'dark')
			])
		]);

		var actionCard = E('div', { 'class': 'zont-card' }, [
			E('div', { 'class': 'zont-card-head' }, [
				E('div', { 'class': 'zont-card-head-left' }, [
					E('div', { 'class': 'zont-kicker' }, 'OPTICAL LINK CONTROL'),
					E('h3', { 'class': 'zont-card-title' }, [
						api.svgIcon('fiber', 16),
						E('span', {}, '上联光路控制与校准操作')
					])
				]),
				api.badge('info', '即时执行', false)
			]),
			actionRow('重新注册光猫', '请求重新注册，期间会中断光纤业务。',
				E('button', {
					'type': 'button',
					'class': 'cbi-button cbi-button-action',
					'click': function(ev) { self.runAction(ev.currentTarget, 'register', '重新注册光猫'); }
				}, '重新注册')),
			actionRow('重载光猫配置', '将 /etc/config/pon 参数同步至内核驱动与 zte-pond。',
				E('button', {
					'type': 'button',
					'class': 'cbi-button cbi-button-neutral',
					'click': function(ev) { self.runAction(ev.currentTarget, 'apply', '重载光猫配置'); }
				}, '重载配置')),
			actionRow('重新校准 BOSA 光模块', '从原厂校准分区读取校准数据并写入光模块。',
				E('button', {
					'type': 'button',
					'class': 'cbi-button cbi-button-neutral',
					'click': function(ev) { self.runAction(ev.currentTarget, 'calibrate', '光模块校准'); }
				}, '执行校准')),
			actionRow('临时停用光口', '请求停止光口和 zte-pond，可能断网。此操作不修改开机配置。',
				E('button', {
					'type': 'button',
					'class': 'cbi-button cbi-button-negative',
					'click': function(ev) {
						var btn = ev.currentTarget;
						ui.showModal('确认停用光口', [
							E('p', {}, '请求停用光口可能中断宽带。驱动回执不能证明激光器已停止发光，确定继续？'),
							E('div', { 'class': 'button-row right' }, [
								E('button', { 'type': 'button', 'class': 'cbi-button cbi-button-neutral', 'click': ui.hideModal }, '取消'),
								' ',
								E('button', {
									'type': 'button',
									'class': 'cbi-button cbi-button-negative',
									'click': function() { ui.hideModal(); self.runAction(btn, 'stop', '停用光口'); }
								}, '确认停用')
							])
						], 'cbi-modal');
					}
				}, '停用光口'))
		]);

		var backupCard = E('div', { 'class': 'zont-card' }, [
			E('div', { 'class': 'zont-card-head' }, [
				E('div', { 'class': 'zont-card-head-left' }, [
					E('div', { 'class': 'zont-kicker' }, 'FACTORY MTD PARTITIONS'),
					E('h3', { 'class': 'zont-card-title' }, [
						api.svgIcon('shield', 16),
						E('span', {}, '原厂分区身份与二进制备份')
					])
				]),
				api.badge('muted', fac.param_partition || '分区未上报', false)
			]),
			E('div', { 'class': 'zont-kv-list', 'style': 'margin-bottom: 10px;' }, [
				kvRow('设备型号', fac.model || '-'),
				kvRow('出厂 SN', fac.sn || '-'),
				kvRow('出厂 MAC', fac.mac || '-'),
				kvRow('关键 MTD 分区', '参数 ' + (fac.param_partition || '-') + ' · 校准 ' + (opt.calib_partition || '-'))
			]),
			actionRow('备份原厂参数与校准分区', '下载保存原始 parameter tags 与 BOSA 校准二进制镜像。',
				E('div', { 'style': 'display:flex; flex-wrap:wrap; gap:6px;' }, [
					E('button', {
						'type': 'button',
						'class': 'cbi-button cbi-button-neutral',
						'click': function(ev) { self.runBackupDownload(ev.currentTarget, 'backup-param', 'zte-pon-mtd-param.bin', '参数分区备份'); }
					}, '参数分区 (.bin)'),
					E('button', {
						'type': 'button',
						'class': 'cbi-button cbi-button-neutral',
						'click': function(ev) { self.runBackupDownload(ev.currentTarget, 'backup-calib', 'zte-pon-mtd-calib.bin', '校准分区备份'); }
					}, '校准分区 (.bin)')
				])),
			actionRow('导出诊断压缩包', '含光路快照、事件和报文，可能包含身份与认证信息，请妥善保管。',
				E('button', {
					'type': 'button',
					'class': 'cbi-button cbi-button-action',
					'click': function(ev) { self.runBackupDownload(ev.currentTarget, 'collect-debug', 'zte-pon-debug.tar.gz', '诊断包'); }
				}, '导出 .tar.gz'))
		]);

		var consoleTagEl = E('span', {}, 'zte-pon-mgr events');
		this.outputEl = E('textarea', {
			'class': 'zont-textarea',
			'readonly': 'readonly',
			'wrap': 'off',
			'rows': '16'
		}, formatEventsText(this.eventsList));

		this.consoleWrapEl = E('div', { 'class': 'zont-console-tray', 'style': 'display:none;' }, [
			E('div', { 'class': 'zont-console-bar' }, [ consoleTagEl, E('span', {}, 'READ-ONLY SNAPSHOT') ]),
			this.outputEl
		]);

		/* Event Timeline Filter & Search Bar */
		var evFilters = [
			{ key: 'all', label: '全部事件' },
			{ key: 'link', label: '链路与状态' },
			{ key: 'proto', label: '协议与认证' },
			{ key: 'err', label: '告警与错误' }
		];
		this.eventChipEls = [];
		var evSearchInput = E('input', {
			'type': 'search',
			'class': 'zont-search-input',
			'placeholder': '搜索事件关键字…',
			'input': function(ev) {
				self.eventQuery = ev.currentTarget.value || '';
				self.renderEventsTable();
			}
		});
		var evRawBtn = E('button', {
			'type': 'button',
			'class': 'zont-btn-outline',
			'click': function() {
				self.eventRawMode = !self.eventRawMode;
				evRawBtn.textContent = self.eventRawMode ? '切换结构化列表' : '切换原始文本';
				self.eventsWrapEl.style.display = self.eventRawMode ? 'none' : '';
				self.consoleWrapEl.style.display = self.eventRawMode ? '' : 'none';
			}
		}, '切换原始文本');

		var eventBarEl = E('div', { 'class': 'zont-toolbar' }, evFilters.map(function(fl) {
			var chip = E('button', {
				'type': 'button',
				'class': 'zont-filter-chip' + (self.eventFilter === fl.key ? ' is-active' : ''),
				'click': function() {
					self.eventFilter = fl.key;
					self.eventChipEls.forEach(function(c, idx) {
						c.className = 'zont-filter-chip' + (evFilters[idx].key === fl.key ? ' is-active' : '');
					});
					self.renderEventsTable();
				}
			}, fl.label);
			self.eventChipEls.push(chip);
			return chip;
		}).concat([
			E('span', { 'class': 'zont-toolbar-spacer' }),
			evSearchInput,
			evRawBtn
		]));

		this.eventsWrapEl = E('div', { 'class': 'zont-table-wrap' });
		this.renderEventsTable();

		/* OMCI Packet Filter & Search Bar */
		var filters = [
			{ key: 'all', label: '全部帧' },
			{ key: 'err', label: '仅异常 / MIC 失败' },
			{ key: 'sec', label: 'ME 332 / 131 安全认证' },
			{ key: 'flow', label: 'VLAN & GEM 业务流' }
		];
		this.filterChipEls = [];
		var omciSearchInput = E('input', {
			'type': 'search',
			'class': 'zont-search-input',
			'placeholder': '按 ME / Class ID / Hex 筛选…',
			'input': function(ev) {
				self.omciQuery = ev.currentTarget.value || '';
				self.selectedOmciIdx = null;
				self.renderOmciTable();
			}
		});
		var filterBarEl = E('div', { 'class': 'zont-toolbar', 'style': 'display:none;' },
			filters.map(function(fl) {
				var chip = E('button', {
					'type': 'button',
					'class': 'zont-filter-chip' + (self.omciFilter === fl.key ? ' is-active' : ''),
					'click': function() {
						self.omciFilter = fl.key;
						self.selectedOmciIdx = null;
						self.filterChipEls.forEach(function(c, idx) {
							c.className = 'zont-filter-chip' + (filters[idx].key === fl.key ? ' is-active' : '');
						});
						self.renderOmciTable();
					}
				}, fl.label);
				self.filterChipEls.push(chip);
				return chip;
			}).concat([
				E('span', { 'class': 'zont-toolbar-spacer' }),
				omciSearchInput
			])
		);

		this.omciWrapEl = E('div', { 'class': 'zont-table-wrap', 'style': 'display:none;' });
		this.omciHexEl = E('div', { 'class': 'zont-hex-detail', 'style': 'display:none;' });

		var switchInspectorMode = function(mode) {
			self.activeMode = mode;
			var isOmci = mode === 'omci';
			var isEvents = mode === 'events';
			filterBarEl.style.display = isOmci ? '' : 'none';
			self.omciWrapEl.style.display = isOmci ? '' : 'none';
			if (!isOmci) self.omciHexEl.style.display = 'none';
			eventBarEl.style.display = isEvents ? '' : 'none';
			self.eventsWrapEl.style.display = (isEvents && !self.eventRawMode) ? '' : 'none';
			self.consoleWrapEl.style.display = (!isOmci && (!isEvents || self.eventRawMode)) ? '' : 'none';
		};

		var diagCard = E('div', { 'class': 'zont-card' }, [
			E('div', { 'class': 'zont-card-head' }, [
				E('div', { 'class': 'zont-card-head-left' }, [
					E('div', { 'class': 'zont-kicker' }, 'STRUCTURED PACKET & EVENT INSPECTOR'),
					E('h3', { 'class': 'zont-card-title' }, [
						api.svgIcon('terminal', 16),
						E('span', {}, epon ? 'EPON 运行事件与硬件控制台' : '结构化抓包分析与底层运行事件台')
					])
				]),
				api.badge('muted', '只读快照', false)
			]),
			E('div', { 'class': 'zont-toolbar' }, [
				epon ? '' : E('button', {
					'type': 'button',
					'class': 'cbi-button cbi-button-action',
					'click': function(ev) {
						var b = ev.currentTarget;
						b.disabled = true;
						self.omciData = null;
						self.selectedOmciIdx = null;
						switchInspectorMode('omci');
						dom.content(self.omciWrapEl, E('div', { 'class': 'zont-empty' }, '正在读取内核环形抓包缓冲区...'));
						api.execMgrJson('capture-omci-json').then(function(d) {
							if (!d || !Array.isArray(d.frames)) throw new Error('报文格式异常');
							self.omciData = d;
							self.renderOmciTable();
						}).catch(function(err) {
							dom.content(self.omciWrapEl, E('div', { 'class': 'zont-empty zont-err' },
								'抓取失败：' + (err && err.message ? err.message : String(err))));
						}).then(function() { b.disabled = false; });
					}
				}, '结构化 OMCI 抓包分析'),
				E('button', {
					'type': 'button',
					'class': 'cbi-button cbi-button-neutral',
					'click': function(ev) {
						var b = ev.currentTarget;
						b.disabled = true;
						switchInspectorMode('events');
						consoleTagEl.textContent = 'zte-pon-mgr events';
						api.execMgr('events').then(function(raw) {
							self.eventsList = parseEvents(raw);
							self.outputEl.value = formatEventsText(self.eventsList);
							self.renderEventsTable();
						}).catch(function(err) {
							self.eventsList = [];
							self.outputEl.value = '读取失败：' + (err && err.message ? err.message : String(err));
							self.renderEventsTable();
						}).then(function() { b.disabled = false; });
					}
				}, '运行事件流 (zte-pond)'),
				E('button', {
					'type': 'button',
					'class': 'cbi-button cbi-button-neutral',
					'click': function(ev) {
						var b = ev.currentTarget;
						b.disabled = true;
						switchInspectorMode('console');
						consoleTagEl.textContent = 'zte-pon-mgr hw-regs';
						self.outputEl.value = '正在读取 ZX279133 PON / NPU 硬件寄存器...';
						api.execMgr('hw-regs').then(function(txt) {
							self.outputEl.value = txt || '(无输出)';
						}).catch(function(err) {
							self.outputEl.value = '读取失败：' + (err && err.message ? err.message : String(err));
						}).then(function() { b.disabled = false; });
					}
				}, 'PON / NPU 寄存器快照'),
				hasFttr ? E('button', {
					'type': 'button',
					'class': 'cbi-button cbi-button-neutral',
					'click': function(ev) {
						var b = ev.currentTarget;
						b.disabled = true;
						switchInspectorMode('console');
						consoleTagEl.textContent = 'zte-miniolt-ctl counters';
						self.outputEl.value = '正在读取 ZX279201 Mini-OLT 硬件计数器快照...';
						api.execMiniOltCounters().then(function(txt) {
							self.outputEl.value = txt || '(无输出)';
						}).catch(function(err) {
							self.outputEl.value = '计数器读取失败：' + (err && err.message ? err.message : String(err));
						}).then(function() { b.disabled = false; });
					}
				}, 'Mini-OLT 硬件计数器快照') : '',
				E('span', { 'class': 'zont-toolbar-spacer' }),
				E('button', {
					'type': 'button',
					'class': 'zont-btn-outline',
					'click': function() {
						var txt = self.activeMode === 'omci'
							? (self.omciWrapEl.innerText || '')
							: (self.outputEl.value || '');
						copyText(txt).then(function() {
							api.notify('info', '诊断内容已复制到剪贴板。');
						}).catch(function(err) {
							api.notify('error', '复制失败：' + (err && err.message ? err.message : String(err)));
						});
					}
				}, '复制当前输出')
			]),
			filterBarEl,
			eventBarEl,
			this.omciWrapEl,
			this.omciHexEl,
			this.eventsWrapEl,
			this.consoleWrapEl
		]);

		return E('div', { 'class': 'zont-page' }, [
			headerEl,
			this.loadError ? E('div', { 'class': 'alert-message error' }, '状态读取异常：' + this.loadError) : '',
			E('div', { 'class': 'zont-grid-2' }, [ actionCard, backupCard ]),
			this.renderMiniOltControlCard(fttr, minioltCli),
			diagCard
		]);
	},

	handleSave: null,
	handleSaveApply: null,
	handleReset: null
});
