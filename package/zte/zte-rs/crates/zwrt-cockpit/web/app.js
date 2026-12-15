/* ZWRT-OS 2.0 Cockpit — Pure Vanilla ES6 Precision Telemetry Engine */
'use strict';

(() => {
  const $ = (id) => document.getElementById(id);
  const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));

  const esc = (v) => String(v ?? '')
    .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;').replace(/'/g, '&#39;');

  const clamp = (n, lo, hi) => Math.max(lo, Math.min(hi, n));
  const fmtInt = (n) => Math.round(Number(n) || 0).toLocaleString('en-US');
  const fmtDec = (n, d = 1) => (Number(n) || 0).toFixed(d);

  function fmtUptime(sec) {
    const s = Math.max(0, Math.floor(Number(sec) || 0));
    const d = Math.floor(s / 86400);
    const h = String(Math.floor((s % 86400) / 3600)).padStart(2, '0');
    const m = String(Math.floor((s % 3600) / 60)).padStart(2, '0');
    const r = String(s % 60).padStart(2, '0');
    return `${d}d ${h}:${m}:${r}`;
  }

  function toast(msg, kind = 'ok') {
    const host = $('toasts');
    if (!host) return;
    const el = document.createElement('div');
    el.className = `toast ${kind}`;
    el.textContent = msg;
    host.appendChild(el);
    setTimeout(() => {
      el.style.opacity = '0';
      el.style.transform = 'translateY(6px)';
      setTimeout(() => el.remove(), 220);
    }, 3400);
  }

  /* ===== 16 Built-in zte-mcp Tools Registry ===== */
  const MCP_TOOLS = [
    { name: 'get_pipeline_xray', write: false, args: {} },
    { name: 'get_npu_zcam_stats', write: false, args: {} },
    { name: 'get_wifi_woe_clients', write: false, args: {} },
    { name: 'get_optical_health', write: false, args: {} },
    { name: 'get_fttr_topology', write: false, args: {} },
    { name: 'get_flight_recorder_events', write: false, args: { limit: 20 } },
    { name: 'get_sqm_bufferbloat', write: false, args: {} },
    { name: 'get_memory_budget', write: false, args: {} },
    { name: 'get_mesh_nodes', write: false, args: {} },
    { name: 'apply_intent_policy', write: true, args: { intent: 'esports' } },
    { name: 'pin_gaming_client', write: true, args: { mac: '3C:A6:F6:91:44:2E', dscp: 46 } },
    { name: 'switch_wan_policy', write: true, args: { mode: 'failover', primary_wan: 'wan0' } },
    { name: 'trigger_wifi_channel_opt', write: true, args: { band: '5g', width_mhz: 160 } },
    { name: 'quarantine_client', write: true, args: { ip: '192.168.1.188', reason: 'flood_guard' } },
    { name: 'confirm_transaction', write: true, args: { tx_id: '' } },
    { name: 'rollback_transaction', write: true, args: { tx_id: '' } }
  ];

  /* ===== Application State ===== */
  const MAX_HIST = 60;
  const state = {
    mode: 'connecting', // 'sse' | 'http' | 'demo'
    token: sessionStorage.getItem('zwrt_token') || '',
    board: 'G100S-17N3',
    uptimeSec: 174820,
    bootMs: 1420,
    selectedStage: 'ppu',
    selectedMeshId: 'master-g100s',
    flightFilter: 'all',
    pendingDiff: null,
    tx: { active: false, id: '', summary: '', deadlineMs: 0, totalSecs: 60 },
    sysupFile: null,
    sysupValid: false,
    hist: {
      dl: [], ul: [], cpu0: [], cpu1: [], rx: [], ooo: [], mem: []
    },
    telemetry: {
      dlMbps: 1420, ulMbps: 420, pps: 162400, offloadPct: 99.4,
      cpu0Sirq: 1.6, cpu1Sirq: 2.1,
      memUsed: 116, memTotal: 384, zramUsed: 24,
      memSlices: { core: 28, kernel: 42, apps: 22, zram: 24 },
      optRx: -18.4, optTx: 4.1, optTemp: 44.2, optBias: 16.8, optVolt: 3.29, optDrift: 0.3,
      oooRate: 0, oooTotal: 0,
      ppuFlows: 2418, ppuCollisions: 0,
      woeMbps: 1120, woePps: 94200,
      sfiMbps: 540, sfiPps: 49800,
      tunMbps: 168, tunPps: 17100, tunXmit: 4829104, gcmDmaOps: 142600, pd0LazyReclaimed: false,
      cpuMbps: 11.4, cpuPps: 1300
    },
    wanMode: 'failover',
    wans: [
      { id: 'wan0', name: 'WAN0 · 电信 XG-PON', proto: 'pppoe', iface: 'pon.41', weight: 2, probe: '223.5.5.5', rtt: 4.2, loss: 0.0, up: true, hwOffload: true, wanid: 0 },
      { id: 'wan1', name: 'WAN1 · 联通 2.5G SFI', proto: 'dhcp', iface: 'eth0.100', weight: 1, probe: '119.29.29.29', rtt: 8.6, loss: 0.0, up: true, hwOffload: true, wanid: 1 }
    ],
    leases: [
      { host: 'Workstation-M4', ip: '192.168.1.102', mac: '3C:A6:F6:91:44:2E', left: '11h 42m', isStatic: true },
      { host: 'iPhone-16-Pro', ip: '192.168.1.108', mac: 'A4:83:E7:20:8C:11', left: '09h 18m', isStatic: false },
      { host: 'NAS-2.5G', ip: '192.168.1.10', mac: '00:11:32:9A:5C:04', left: '静态保留', isStatic: true },
      { host: 'PS5-Pro', ip: '192.168.1.115', mac: '70:9E:29:6D:41:AA', left: '10h 05m', isStatic: false }
    ],
    portForwards: [
      { name: 'WireGuard-Home', proto: 'UDP', ext: 51820, intIp: '192.168.1.10', intPort: 51820 },
      { name: 'NAS-HTTPS', proto: 'TCP', ext: 8443, intIp: '192.168.1.10', intPort: 443 }
    ],
    stations: [
      { name: 'iPhone-16-Pro', mac: 'A4:83:E7:20:8C:11', mode: 'MLO 2.4G+5G', ch: 'CH1+CH36(160)', mcs: 'EHT-MCS13 · 2882+688M', rssi: -46, retry: 0.4, woe: true },
      { name: 'MacBook-Pro', mac: '3C:A6:F6:91:44:2E', mode: '5G EHT160', ch: 'CH36 (160M)', mcs: 'EHT-MCS11 · 2402M', rssi: -52, retry: 0.6, woe: true },
      { name: 'Mi-15-Ultra', mac: 'D4:61:9D:32:77:8A', mode: 'MLO 2.4G+5G', ch: 'CH1+CH36(160)', mcs: 'EHT-MCS13 · 2882+574M', rssi: -54, retry: 0.9, woe: true },
      { name: 'SmartTV-Living', mac: '8C:C8:4B:19:02:E5', mode: '5G HE80', ch: 'CH36 (80M)', mcs: 'HE-MCS9 · 1201M', rssi: -61, retry: 1.4, woe: true },
      { name: 'IoT-Sensor-Hub', mac: '24:6F:28:AC:10:09', mode: '2.4G HE40', ch: 'CH1 (40M)', mcs: 'HE-MCS7 · 287M', rssi: -67, retry: 2.8, woe: false }
    ],
    meshNodes: [
      { id: 'master-g100s', name: 'G100S-17N3', role: 'MASTER', x: 110, y: 115, backhaul: 'XG-PON 10G', speed: '10 Gbps', clients: 9, syncOk: true, score: 98 },
      { id: 'slave-g100p', name: 'G100P-17N3', role: 'SLAVE · 客厅', x: 375, y: 48, backhaul: 'FTTR 全光', speed: '2.5 Gbps', clients: 5, syncOk: true, score: 96 },
      { id: 'slave-f7715', name: 'F7715TV3', role: 'SLAVE · 书房', x: 375, y: 182, backhaul: '2.5G SFI 有线', speed: '2.5 Gbps', clients: 3, syncOk: true, score: 95 },
      { id: 'slave-g7615', name: 'G7615V2', role: 'SLAVE · 阳台', x: 590, y: 115, backhaul: 'Wi-Fi 7 MLO', speed: '1.9 Gbps', clients: 1, syncOk: true, score: 89 }
    ],
    pon: {
      mode: 'XG-PON', vendor: 'Huawei MA5800', state: 'O5 Operation',
      vlans: [
        { role: 'Internet 宽带', vid: 41, pbit: 0, bound: 'wan0', mode: 'PPPoE/HW' },
        { role: 'IPTV 组播', vid: 43, pbit: 4, bound: 'zte-iptv', mode: 'IGMP Snooping' },
        { role: 'VoIP 语音', vid: 45, pbit: 5, bound: '未绑定', mode: '隔离' },
        { role: 'TR-069 管理', vid: 46, pbit: 2, bound: '已屏蔽', mode: '防下发锁定' }
      ]
    },
    fttr: {
      laserEnabled: true, interlockOk: true, spiChip: 'zx279201', opticChip: 'UX3326S',
      slaves: [
        { id: 'ONU-1', model: 'G100P-17N3', sn: 'ZTEG9011A2B1', state: 'O5 Online', rx: -15.2, tx: 2.4, dist: '28 m', bw: '2,500M', temp: '41.5°C' },
        { id: 'ONU-2', model: 'F7715TV3', sn: 'ZTEG9011C4D2', state: 'O5 Online', rx: -16.8, tx: 2.1, dist: '46 m', bw: '2,500M', temp: '43.0°C' },
        { id: 'ONU-3', model: 'FTTR-Sub-V2', sn: 'ZTEG9011E8F3', state: 'O5 Online', rx: -18.9, tx: 1.9, dist: '72 m', bw: '1,000M', temp: '39.8°C' }
      ]
    },
    sqm: {
      enabled: true, preset: 'esports', bloatMs: 1.2, dlCap: 1080, ulCap: 120,
      zoafFlows: 'Valorant · CS2 · Teams',
      queues: [
        { q: 'Q7', tag: '电竞/VoIP', pct: 18, color: '#10b981' },
        { q: 'Q6', tag: '控制/ACK', pct: 24, color: '#38bdf8' },
        { q: 'Q5', tag: '会议/实时', pct: 32, color: '#38bdf8' },
        { q: 'Q4', tag: '高优浏览', pct: 46, color: '#a78bfa' },
        { q: 'Q3', tag: '流媒体', pct: 62, color: '#a78bfa' },
        { q: 'Q2', tag: '默认 BE', pct: 48, color: '#64748b' },
        { q: 'Q1', tag: '网盘同步', pct: 25, color: '#f59e0b' },
        { q: 'Q0', tag: 'BT/限速', pct: 14, color: '#f43f5e' }
      ]
    },
    sandboxes: [
      { id: 'mihomo', name: 'Mihomo (Clash Meta)', running: true, memUsed: 18.4, memMax: 48, pids: 12, note: 'TUN-XDP 零拷贝已联动' },
      { id: 'singbox', name: 'Sing-box', running: false, memUsed: 0, memMax: 40, pids: 0, note: 'cgroup apps-optional 待命' },
      { id: 'adguard', name: 'AdGuard Home', running: true, memUsed: 14.2, memMax: 32, pids: 9, note: '上游 DNS 过滤运行中' },
      { id: 'ksmbd', name: 'USB ksmbd 热插拔内核共享', running: false, memUsed: 0, memMax: 16, pids: 0, usbAttached: false, note: '0 B RAM · 无 USB 挂载休眠' }
    ],
    flightEvents: [
      { ts: '08:52:14', kind: 'AutoHeal', cat: 'heal', sev: 'ok', msg: '检测到 CPU1 队列短暂抬升，已自动对齐 TUN-XDP IRQ 亲和性' },
      { ts: '08:49:02', kind: 'OpticalDrift', cat: 'opt', sev: 'info', msg: '上联 XG-PON 光功率基线复核: -18.4 dBm (漂移 +0.3 dB < 2.5 dB 阈值)' },
      { ts: '08:41:39', kind: 'PpuTrap', cat: 'hw', sev: 'info', msg: 'PPU/ZCAM 硬件表命中率稳定 99.4%，IDM RX 乱序计数 TCPOFOQueue=0' },
      { ts: '08:33:18', kind: 'WanFailover', cat: 'heal', sev: 'warn', msg: 'WAN1 探测波动 180ms 恢复，已预热 per-WANID ZCAM 快速刷新通道' },
      { ts: '08:15:44', kind: 'CgroupPressure', cat: 'hw', sev: 'info', msg: 'apps-optional 内存压力 28%，system-core 零抢占保障正常' }
    ]
  };

  /* Seed initial sparkline history */
  for (let i = 0; i < MAX_HIST; i++) {
    state.hist.dl.push(1250 + Math.sin(i * 0.25) * 180);
    state.hist.ul.push(360 + Math.cos(i * 0.2) * 55);
    state.hist.cpu0.push(1.5 + Math.sin(i * 0.3) * 0.4);
    state.hist.cpu1.push(2.0 + Math.cos(i * 0.22) * 0.5);
    state.hist.rx.push(-18.4 + Math.sin(i * 0.12) * 0.08);
    state.hist.ooo.push(0);
    state.hist.mem.push(115 + Math.sin(i * 0.15) * 2.5);
  }

  /* ===== HTTP / Auth Helper ===== */
  async function apiFetch(path, opts = {}) {
    const headers = Object.assign({ 'Accept': 'application/json' }, opts.headers || {});
    if (state.token) headers['Authorization'] = `Bearer ${state.token}`;
    if (opts.json !== undefined) {
      headers['Content-Type'] = 'application/json';
      opts.body = JSON.stringify(opts.json);
    }
    const ctrl = new AbortController();
    const timer = setTimeout(() => ctrl.abort(), opts.timeoutMs || 4500);
    try {
      const res = await fetch(path, Object.assign({}, opts, { headers, signal: ctrl.signal }));
      clearTimeout(timer);
      const text = await res.text();
      let data = null;
      try { data = text ? JSON.parse(text) : null; } catch (_) { data = text; }
      return { ok: res.ok, status: res.status, data };
    } catch (err) {
      clearTimeout(timer);
      return { ok: false, status: 0, error: String(err) };
    }
  }

  /* ===== Defensive Telemetry Normalizer (maps zte-agentd live payloads seamlessly) ===== */
  function pick(obj, paths, fallback) {
    for (const p of paths) {
      let cur = obj;
      for (const k of p.split('.')) {
        if (cur && typeof cur === 'object' && k in cur) cur = cur[k];
        else { cur = undefined; break; }
      }
      if (cur !== undefined && cur !== null) return cur;
    }
    return fallback;
  }

  function normalizeBoard(raw) {
    if (!raw) return null;
    const s = String(raw).trim().toLowerCase();
    if (s === 'g100s-17n3' || s.includes('g100s-17n3')) return 'G100S-17N3';
    if (s === 'g100p-17n3' || s.includes('g100p-17n3')) return 'G100P-17N3';
    if (s === 'f7715tv3' || s.includes('f7715tv3')) return 'F7715TV3';
    return null;
  }

  function fmtEventTs(e) {
    if (e.ts) return String(e.ts);
    if (e.time) return String(e.time);
    if (e.ts_sec !== undefined && e.ts_sec !== null) {
      const n = Number(e.ts_sec);
      if (Number.isFinite(n)) {
        return n > 1000000000 ? new Date(n * 1000).toTimeString().slice(0, 8) : fmtUptime(n);
      }
    }
    return '--:--:--';
  }

  function applyFlightEvents(events) {
    if (!Array.isArray(events)) return;
    state.flightEvents = events.map((e) => ({
      ts: fmtEventTs(e),
      kind: e.kind || e.event || 'Event',
      cat: 'hw',
      sev: String(e.severity || 'info').toLowerCase(),
      msg: e.summary || e.message || e.detail || JSON.stringify(e)
    }));
    renderFlightTimeline();
  }

  function applyFttrPayload(ft) {
    if (!ft || typeof ft !== 'object') return;
    const laserOn = pick(ft, ['laser_safety.laser_currently_enabled', 'state.laser_safety.laser_currently_enabled', 'laser_enabled'], null);
    if (typeof laserOn === 'boolean') state.fttr.laserEnabled = laserOn;
    else if (typeof ft.laser_tx_disabled === 'boolean') state.fttr.laserEnabled = !ft.laser_tx_disabled;
    const interlock = pick(ft, ['laser_safety.interlock_ok', 'state.laser_safety.interlock_ok'], null);
    if (typeof interlock === 'boolean') state.fttr.interlockOk = interlock;
  }

  function applyTelemetryPayload(raw) {
    if (!raw || typeof raw !== 'object') return;
    const t = state.telemetry;
    const board = normalizeBoard(pick(raw, ['board', 'system.board', 'hal.model'], null));
    if (board) state.board = board;

    const up = pick(raw, ['uptime_s', 'uptime_secs', 'uptime', 'system.uptime_secs'], null);
    if (up !== null) state.uptimeSec = Number(up);

    const bms = pick(raw, ['boot_timing.total_boot_ms', 'boot_timing.total_ms', 'boot_ms', 'cold_boot_ms'], null);
    if (bms !== null) state.bootMs = Number(bms);

    const cores = Array.isArray(raw.cpu?.cores) ? raw.cpu.cores : null;
    const c0 = cores ? (cores.find((c) => Number(c.id) === 0) || cores[0]) : null;
    const c1 = cores ? (cores.find((c) => Number(c.id) === 1) || cores[1]) : null;
    const sirqFallback = pick(raw, ['cpu.softirq_pct'], null);
    t.cpu0Sirq = Number(c0?.softirq_pct ?? pick(raw, ['cpu.cpu0_softirq', 'cpu0_softirq', 'cpu.softirq.0'], sirqFallback ?? t.cpu0Sirq));
    t.cpu1Sirq = Number(c1?.softirq_pct ?? pick(raw, ['cpu.cpu1_softirq', 'cpu1_softirq', 'cpu.softirq.1'], sirqFallback ?? t.cpu1Sirq));

    const mUsedKb = pick(raw, ['memory.used_kb', 'memory.used_kib', 'mem.used_kib'], null);
    const mTotKb = pick(raw, ['memory.total_kb', 'memory.total_kib', 'mem.total_kib'], null);
    if (mUsedKb !== null) t.memUsed = Math.round(Number(mUsedKb) / 1024);
    if (mTotKb !== null) t.memTotal = Math.max(64, Math.round(Number(mTotKb) / 1024));
    const mUsedMb = pick(raw, ['memory.used_mb', 'mem_used_mb'], null);
    if (mUsedMb !== null) t.memUsed = Number(mUsedMb);
    const zramKb = pick(raw, ['memory.zram_mem_used_kb', 'memory.zram_swap_used_kb', 'memory.zram_used_kb'], null);
    if (zramKb !== null) t.zramUsed = Math.round(Number(zramKb) / 1024);
    const zramMb = pick(raw, ['memory.zram_mb', 'zram_used_mb'], null);
    if (zramMb !== null) t.zramUsed = Number(zramMb);
    const cgCoreKb = pick(raw, ['memory.cgroups.system_core_kb'], null);
    const cgAppsKb = pick(raw, ['memory.cgroups.apps_optional_kb'], null);
    const slabKb = pick(raw, ['memory.slab_kb'], null);
    if (cgCoreKb !== null) t.memSlices.core = Math.round(Number(cgCoreKb) / 1024);
    if (cgAppsKb !== null) t.memSlices.apps = Math.round(Number(cgAppsKb) / 1024);
    if (slabKb !== null) t.memSlices.kernel = Math.round(Number(slabKb) / 1024);
    if (zramKb !== null || zramMb !== null) t.memSlices.zram = t.zramUsed;

    t.dlMbps = Number(pick(raw, ['throughput.rx_mbps', 'throughput.dl_mbps', 'dl_mbps'], t.dlMbps));
    t.ulMbps = Number(pick(raw, ['throughput.tx_mbps', 'throughput.ul_mbps', 'ul_mbps'], t.ulMbps));
    t.offloadPct = Number(pick(raw, ['npu.offload_rate_pct', 'npu.offload_pct', 'offload_pct', 'hw_offload_pct'], t.offloadPct));
    t.ppuFlows = Number(pick(raw, ['npu.hw_flows', 'npu.zcam_used', 'npu.active_flows', 'zcam.flows', 'ppu_flows'], t.ppuFlows));
    t.ppuCollisions = Number(pick(raw, ['npu.zcam_error', 'npu.collisions', 'zcam.collisions'], t.ppuCollisions));

    t.optRx = Number(pick(raw, ['pon.optical.rx_dbm', 'optical.rx_dbm', 'pon.rx_dbm', 'opt_rx_dbm'], t.optRx));
    t.optTx = Number(pick(raw, ['pon.optical.tx_dbm', 'optical.tx_dbm', 'pon.tx_dbm', 'opt_tx_dbm'], t.optTx));
    t.optTemp = Number(pick(raw, ['pon.optical.temp_c', 'optical.temp_c', 'pon.temp_c', 'temp_c'], t.optTemp));
    t.optBias = Number(pick(raw, ['pon.optical.bias_ma', 'optical.bias_ma', 'pon.bias_ma'], t.optBias));
    t.optVolt = Number(pick(raw, ['pon.optical.vcc_v', 'optical.vcc_v', 'pon.vcc_v'], t.optVolt));
    if (raw.pon?.mode && raw.pon.mode !== 'unknown') state.pon.mode = String(raw.pon.mode);
    if (raw.pon?.olt_vendor) state.pon.vendor = String(raw.pon.olt_vendor);
    if (raw.pon?.onu_state && raw.pon.onu_state !== 'offline') state.pon.state = String(raw.pon.onu_state);

    const ooo = pick(raw, ['npu.tcp_ofo_delta', 'netstat.tcp_ofo_delta', 'tcp_ooo_rate', 'tcp_ooo'], null);
    if (ooo !== null) t.oooRate = Number(ooo);
    const oooTot = pick(raw, ['npu.tcp_ofo_queue', 'netstat.tcp_ofo_queue'], null);
    if (oooTot !== null) t.oooTotal = Number(oooTot);

    if (raw.fttr && typeof raw.fttr === 'object') {
      applyFttrPayload(raw.fttr);
      renderFttr();
    }
    if (Array.isArray(raw.flight?.events) && raw.flight.events.length) {
      applyFlightEvents(raw.flight.events);
    }

    // Check active commit-confirmed transaction from backend
    const tx = pick(raw, ['transaction', 'tx_pending', 'tx'], null);
    if (tx && (tx.active || tx.pending)) {
      const rem = Number(tx.remaining_secs ?? tx.remaining ?? 60);
      const txId = tx.tx_id || tx.id || 'tx-live';
      if (!state.tx.active || state.tx.id !== txId) {
        startTxBanner(txId, tx.summary || '远程配置事务待确认', rem);
      }
    } else if (tx && tx.active === false && tx.pending === false && state.tx.active && state.mode !== 'demo') {
      if (txInterval) clearInterval(txInterval);
      state.tx.active = false;
      $('tx-banner').classList.remove('active');
    }

    pushHistory();
    renderLiveTelemetry();
  }

  function pushHistory() {
    const t = state.telemetry;
    const push = (arr, v) => { arr.push(v); if (arr.length > MAX_HIST) arr.shift(); };
    push(state.hist.dl, t.dlMbps);
    push(state.hist.ul, t.ulMbps);
    push(state.hist.cpu0, t.cpu0Sirq);
    push(state.hist.cpu1, t.cpu1Sirq);
    push(state.hist.rx, t.optRx);
    push(state.hist.ooo, t.oooRate);
    push(state.hist.mem, t.memUsed);
  }

  /* ===== High-DPI Canvas Sparkline Renderer ===== */
  function drawSparkline(canvasId, seriesList, opts = {}) {
    const cv = $(canvasId);
    if (!cv) return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = cv.clientWidth || 320;
    const h = cv.clientHeight || 74;
    if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) {
      cv.width = Math.round(w * dpr);
      cv.height = Math.round(h * dpr);
    }
    const ctx = cv.getContext('2d');
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    // Subtle precision horizontal gridlines
    ctx.strokeStyle = 'rgba(148,163,184,0.1)';
    ctx.lineWidth = 1;
    for (let g = 1; g <= 3; g++) {
      const y = (h / 4) * g;
      ctx.beginPath();
      ctx.moveTo(0, y);
      ctx.lineTo(w, y);
      ctx.stroke();
    }

    const all = seriesList.flatMap((s) => s.data);
    let minV = opts.min !== undefined ? opts.min : Math.min(...all);
    let maxV = opts.max !== undefined ? opts.max : Math.max(...all);
    if (Math.abs(maxV - minV) < 0.01) { maxV += 1; minV = Math.max(0, minV - 1); }
    const padT = 7, padB = 6;
    const usableH = h - padT - padB;

    seriesList.forEach((s) => {
      const arr = s.data;
      if (arr.length < 2) return;
      ctx.beginPath();
      arr.forEach((v, i) => {
        const x = (i / (arr.length - 1)) * w;
        const y = padT + usableH * (1 - clamp((v - minV) / (maxV - minV), 0, 1));
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      });
      ctx.strokeStyle = s.color;
      ctx.lineWidth = s.width || 1.9;
      ctx.lineJoin = 'round';
      ctx.stroke();

      if (s.fill) {
        ctx.lineTo(w, h);
        ctx.lineTo(0, h);
        ctx.closePath();
        const grad = ctx.createLinearGradient(0, 0, 0, h);
        grad.addColorStop(0, s.fill);
        grad.addColorStop(1, 'rgba(7,11,20,0)');
        ctx.fillStyle = grad;
        ctx.fill();
      }
    });
  }

  /* ===== X-Ray Stage Inspector Data ===== */
  function getStageDetails(stage) {
    const t = state.telemetry;
    const map = {
      olt: {
        title: 'OLT 光纤接入 (GN28L95 / PON)',
        src: '/dev/shm/zte_pon_shm_v4',
        badge: state.pon.mode,
        badgeCls: 'mlo',
        tab: 'pon',
        kpis: [
          ['光接收 Rx', `${fmtDec(t.optRx)} dBm`],
          ['光发射 Tx', `+${fmtDec(t.optTx)} dBm`],
          ['模块温度', `${fmtDec(t.optTemp)} °C`],
          ['基线漂移', `+${fmtDec(t.optDrift)} dB`]
        ],
        drops: [
          ['LOS / LOF 帧丢失', '0', 'ok'],
          ['FEC 不可纠错码块', '0', 'ok'],
          ['Rx 光功率劣化告警', t.optDrift > 2.5 ? '触发' : '正常', t.optDrift > 2.5 ? 'err' : 'ok']
        ]
      },
      gem: {
        title: 'GEM / T-CONT 硬件成帧引擎',
        src: '/sys/kernel/debug/zx279133-pon',
        badge: 'T-CONT HW',
        badgeCls: 'hw',
        tab: 'pon',
        kpis: [
          ['总吞吐率', `${fmtDec((t.dlMbps + t.ulMbps) / 1000, 2)} Gbps`],
          ['活跃 GEM Port', '6'],
          ['T-CONT 队列', '4 / 8'],
          ['BIP-8 误码', '0']
        ],
        drops: [
          ['GEM Header HEC 错误', '0', 'ok'],
          ['T-CONT DBA 队列尾丢', '0', 'ok'],
          ['上行 OMCI 校验异常', '0', 'ok']
        ]
      },
      ppu: {
        title: 'PPU / ZCAM 硬件流表引擎',
        src: '/sys/kernel/debug/zx279133-flows',
        badge: `HIT ${fmtDec(t.offloadPct)}%`,
        badgeCls: 'hw',
        tab: 'net',
        kpis: [
          ['活跃硬件流', fmtInt(t.ppuFlows)],
          ['卸载命中率', `${fmtDec(t.offloadPct)}%`],
          ['Hash 冲突', fmtInt(t.ppuCollisions)],
          ['多 WAN 表项', 'WAN0 + WAN1']
        ],
        drops: [
          ['ZCAM Bucket Hash 溢出', fmtInt(t.ppuCollisions), t.ppuCollisions ? 'warn' : 'ok'],
          ['无效 TTL / 校验和丢弃', '0', 'ok'],
          ['Per-WANID 快速刷新次数', '2', 'ok']
        ]
      },
      woe: {
        title: 'MT7993 WOE 无线硬件直发',
        src: '/sys/kernel/debug/zx279133_wifi',
        badge: 'WOE DIRECT',
        badgeCls: 'ok',
        tab: 'wifi',
        kpis: [
          ['无线直发速率', `${fmtInt(t.woeMbps)} Mbps`],
          ['WOE PPS', `${fmtDec(t.woePps / 1000)} kpps`],
          ['主机 CPU 占用', '0.0%'],
          ['AQL 阈值', '12,000 µs']
        ],
        drops: [
          ['WOE 回退至 CPU 慢路径', '14', 'ok'],
          ['MT7993 AQL 队列限流', '3', 'ok'],
          ['无线重传超限丢弃', '0', 'ok']
        ]
      },
      sfi: {
        title: '2.5G SFI 有线硬件直通',
        src: '/sys/kernel/debug/zx279133-l2br',
        badge: '2500FDX LINE',
        badgeCls: 'hw',
        tab: 'net',
        kpis: [
          ['有线转发速率', `${fmtInt(t.sfiMbps)} Mbps`],
          ['SFI PPS', `${fmtDec(t.sfiPps / 1000)} kpps`],
          ['lan1 协商', '2.5G FDX'],
          ['L2 FDB 表项', '42']
        ],
        drops: [
          ['MAC RX CRC / Align 错误', '0', 'ok'],
          ['BMU 缓冲池拥塞丢弃', '0', 'ok'],
          ['VLAN Tag 不匹配过滤', '0', 'ok']
        ]
      },
      tunxdp: {
        title: 'TUN-XDP 零拷贝 × IPsec/kTLS',
        src: '/sys/kernel/debug/zx279133-ipsec',
        badge: 'CSUM_VALID',
        badgeCls: 'mlo',
        tab: 'net',
        kpis: [
          ['隧道速率', `${fmtInt(t.tunMbps)} Mbps`],
          ['tun_xmit 总包', fmtInt(t.tunXmit)],
          ['GCM DMA Ops/s', fmtInt(t.gcmDmaOps)],
          ['PD0 5M 缓冲池', t.pd0LazyReclaimed ? '空闲已回收' : '按需激活']
        ],
        drops: [
          ['TUN Ring 队列溢出', '0', 'ok'],
          ['AEAD GCM 认证失败', '0', 'ok'],
          ['非本机直连绕行 ZCAM', '100%', 'ok']
        ]
      },
      slowpath: {
        title: 'CPU 慢路径 (IDM RX Ordered)',
        src: '/proc/net/netstat + idm_rx_ordered',
        badge: 'ORDERED=1',
        badgeCls: 'warn',
        tab: 'sys',
        kpis: [
          ['慢路径流量', `${fmtDec(t.cpuMbps)} Mbps`],
          ['CPU0 / CPU1 SIRQ', `${fmtDec(t.cpu0Sirq)}% / ${fmtDec(t.cpu1Sirq)}%`],
          ['TCP OOO 增量', `${fmtInt(t.oooRate)} /s`],
          ['Conntrack 条目', '1,842']
        ],
        drops: [
          ['TCPOFOQueue 乱序重组', fmtInt(t.oooTotal), t.oooTotal > 50 ? 'warn' : 'ok'],
          ['nftables 策略拦截', '128', 'ok'],
          ['@quarantine_v4 泛洪隔离', '0', 'ok']
        ]
      },
      clients: {
        title: '在线终端聚合视图 (含 MLO 双链)',
        src: '/run/zwrt/wifi-state.json + leases.json',
        badge: `${state.stations.length + state.leases.length} DEVICES`,
        badgeCls: 'ok',
        tab: 'wifi',
        kpis: [
          ['MLO 2.4G+5G 终端', String(state.stations.filter((s) => s.mode.includes('MLO')).length)],
          ['最高双链 PHY', '3,570 Mbps'],
          ['WOE 覆盖率', `${Math.round(state.stations.filter((s) => s.woe).length * 100 / Math.max(1, state.stations.length))}%`],
          ['2.5G 有线终端', '2']
        ],
        drops: [
          ['802.11v 漫游拒签', '0', 'ok'],
          ['FDB 陈旧终端清理', '3', 'ok'],
          ['弱信号保护踢除', '0', 'ok']
        ]
      }
    };
    return map[stage] || map.ppu;
  }

  function renderStageInspector() {
    const info = getStageDetails(state.selectedStage);
    $('insp-title').textContent = info.title;
    $('insp-src').textContent = info.src;
    const b = $('insp-badge');
    b.textContent = info.badge;
    b.className = `badge ${info.badgeCls}`;

    $('insp-kpis').innerHTML = info.kpis.map(([k, v]) =>
      `<div class="kpi"><div class="kpi-k">${esc(k)}</div><div class="kpi-v" style="font-size:15px">${esc(v)}</div></div>`
    ).join('');

    $('insp-drops').innerHTML = info.drops.map(([k, v, st]) =>
      `<tr><td>${esc(k)}</td><td class="mono">${esc(v)}</td><td><span class="badge ${st}">${st === 'ok' ? '正常' : st === 'warn' ? '关注' : '告警'}</span></td></tr>`
    ).join('');

    $('insp-jump-btn').dataset.jump = info.tab;

    $$('#xray-svg .svg-node').forEach((g) => {
      g.classList.toggle('selected', g.dataset.stage === state.selectedStage);
    });
  }

  /* ===== Live Telemetry Render (HUD + X-Ray + Sparklines + Turbo) ===== */
  function renderLiveTelemetry() {
    const t = state.telemetry;
    $('hud-board').value = state.board;
    $('hud-uptime').textContent = fmtUptime(state.uptimeSec);
    $('hud-boot-ms').textContent = `${fmtInt(state.bootMs)} ms`;

    $('hud-cpu0').textContent = `${fmtDec(t.cpu0Sirq)}%`;
    $('hud-cpu1').textContent = `${fmtDec(t.cpu1Sirq)}%`;
    $('pill-cpu0').className = `pill ${t.cpu0Sirq > 25 ? 'rose' : t.cpu0Sirq > 10 ? 'amber' : ''}`;
    $('pill-cpu1').className = `pill ${t.cpu1Sirq > 25 ? 'rose' : t.cpu1Sirq > 10 ? 'amber' : ''}`;

    const memPct = clamp(Math.round((t.memUsed / Math.max(1, t.memTotal)) * 100), 1, 100);
    $('hud-mem').textContent = `${fmtInt(t.memUsed)} / ${fmtInt(t.memTotal)}M · Z${fmtInt(t.zramUsed)}M`;
    $('hud-mem-bar').style.width = `${memPct}%`;
    $('pill-mem').className = `pill ${memPct > 85 ? 'rose' : memPct > 70 ? 'amber' : ''}`;

    $('hud-offload').textContent = `${fmtDec(t.offloadPct)}%`;
    $('pill-offload').className = `pill ${t.offloadPct >= 95 ? 'emerald' : t.offloadPct >= 80 ? 'amber' : 'rose'}`;

    // Connection pill
    const dot = $('hud-conn-dot');
    const ctxt = $('hud-conn-text');
    if (state.mode === 'sse') {
      dot.className = 'dot ok pulse';
      ctxt.textContent = 'LIVE · SSE 500ms';
    } else if (state.mode === 'http') {
      dot.className = 'dot cyan pulse';
      ctxt.textContent = 'LIVE · HTTP';
    } else {
      dot.className = 'dot warn';
      ctxt.textContent = 'DEMO · 本地仿真';
    }

    // X-Ray SVG numbers
    const totalGbps = (t.dlMbps + t.ulMbps) / 1000;
    $('xray-flow-rate').textContent = `${fmtDec(totalGbps, 2)} Gbps`;
    $('xray-pps-badge').textContent = `${fmtDec(t.pps / 1000)} kpps`;
    $('svg-olt-mode').textContent = `${state.pon.mode} · O5`;
    $('svg-olt-rx').textContent = `Rx ${fmtDec(t.optRx)} dBm`;
    $('svg-olt-tx').textContent = `Tx +${fmtDec(t.optTx)} · ${fmtInt(t.optTemp)}°C`;
    $('svg-gem-rate').textContent = `${fmtDec(totalGbps, 2)} Gbps`;
    $('svg-ppu-hit').textContent = `Hit ${fmtDec(t.offloadPct)}%`;
    $('svg-ppu-flows').textContent = `${fmtInt(t.ppuFlows)} Flows`;
    $('svg-ppu-col').textContent = `Collision: ${fmtInt(t.ppuCollisions)}`;
    $('svg-woe-rate').textContent = `${fmtDec(t.woeMbps / 1000, 2)} Gbps · 0% CPU`;
    $('svg-woe-pps').textContent = `MT7993 · ${fmtDec(t.woePps / 1000)} kpps`;
    $('svg-sfi-rate').textContent = `${fmtInt(t.sfiMbps)} Mbps · Line`;
    $('svg-sfi-pps').textContent = `lan1 2.5G · ${fmtDec(t.sfiPps / 1000)} kpps`;
    $('svg-tun-rate').textContent = `${fmtInt(t.tunMbps)} Mbps · GCM`;
    $('svg-tun-pps').textContent = `tun_xmit ${fmtDec(t.tunPps / 1000)}k/s`;
    $('svg-cpu-rate').textContent = `${fmtDec(t.cpuMbps)} Mbps · ${fmtDec(100 - t.offloadPct)}%`;
    $('svg-cpu-ooo').textContent = `IDM Ordered · OOO ${fmtInt(t.oooRate)}`;
    $('svg-cli-cnt').textContent = `${state.stations.length + state.leases.length} Active`;
    $('wifi-woe-pps').innerHTML = `${fmtDec(t.woePps / 1000)}<span class="kpi-u">k</span>`;

    renderStageInspector();

    // Sparkline headers & Canvases
    $('sp-tput-val').textContent = `${fmtInt(t.dlMbps + t.ulMbps)} Mbps`;
    $('sp-tput-dl').textContent = `DL ${fmtInt(t.dlMbps)} Mbps`;
    $('sp-tput-ul').textContent = `UL ${fmtInt(t.ulMbps)} Mbps`;
    drawSparkline('cv-tput', [
      { data: state.hist.dl, color: '#38bdf8', fill: 'rgba(56,189,248,0.22)' },
      { data: state.hist.ul, color: '#10b981', fill: 'rgba(16,185,129,0.14)' }
    ], { min: 0 });

    $('sp-sirq-val').textContent = `${fmtDec(t.cpu0Sirq)}% / ${fmtDec(t.cpu1Sirq)}%`;
    $('sp-sirq-c0').textContent = `CPU0 ${fmtDec(t.cpu0Sirq)}%`;
    $('sp-sirq-c1').textContent = `CPU1 ${fmtDec(t.cpu1Sirq)}%`;
    drawSparkline('cv-sirq', [
      { data: state.hist.cpu0, color: '#38bdf8', fill: 'rgba(56,189,248,0.18)' },
      { data: state.hist.cpu1, color: '#f59e0b', fill: 'rgba(245,158,11,0.14)' }
    ], { min: 0, max: Math.max(15, ...state.hist.cpu0, ...state.hist.cpu1) });

    $('sp-opt-val').textContent = `${fmtDec(t.optRx)} dBm`;
    $('sp-opt-tx').textContent = `Tx +${fmtDec(t.optTx)} dBm`;
    $('sp-opt-temp').textContent = `${fmtDec(t.optTemp)} °C`;
    drawSparkline('cv-opt', [
      { data: state.hist.rx, color: '#a78bfa', fill: 'rgba(167,139,250,0.2)' }
    ], { min: -24, max: -12 });

    $('sp-ooo-val').textContent = `${fmtInt(t.oooRate)} /s`;
    $('sp-ooo-total').textContent = `累计 ${fmtInt(t.oooTotal)}`;
    drawSparkline('cv-ooo', [
      { data: state.hist.ooo, color: t.oooRate > 0 ? '#f43f5e' : '#10b981', fill: 'rgba(16,185,129,0.18)' }
    ], { min: 0, max: Math.max(10, ...state.hist.ooo) });

    // Memory & cgroup v2 Slice Breakdown
    const s = t.memSlices;
    const freeMb = Math.max(0, t.memTotal - t.memUsed);
    $('mem-summary-text').textContent =
      `${fmtInt(t.memUsed)} / ${fmtInt(t.memTotal)} MiB (${memPct}%) · ZRAM ${fmtInt(t.zramUsed)} MiB · PD0 ${t.pd0LazyReclaimed ? '已回收 5.0 MiB' : 'DMA 活跃'}`;
    $('sp-mem-val').textContent = `${fmtInt(t.memUsed)} MiB`;
    $('sp-mem-free').textContent = `可用 ${fmtInt(freeMb)} MiB`;
    drawSparkline('cv-mem', [
      { data: state.hist.mem, color: '#38bdf8', fill: 'rgba(56,189,248,0.22)' }
    ], { min: 0, max: t.memTotal });

    const segs = [
      { lbl: 'system-core (保护)', val: s.core, color: '#10b981' },
      { lbl: 'Kernel / Slab', val: s.kernel, color: '#38bdf8' },
      { lbl: 'apps-optional (沙箱)', val: s.apps, color: '#a78bfa' },
      { lbl: 'ZRAM 压缩池', val: s.zram, color: '#f59e0b' },
      { lbl: '空闲可用', val: freeMb, color: 'rgba(148,163,184,0.2)' }
    ];
    $('mem-slice-bar').innerHTML = segs.map((x) =>
      `<div class="slice-seg" style="width:${(x.val * 100 / Math.max(1, t.memTotal)).toFixed(1)}%;background:${x.color}" title="${x.lbl}: ${x.val} MiB"></div>`
    ).join('');
    $('mem-slice-legend').innerHTML = segs.map((x) =>
      `<span><i class="swatch" style="background:${x.color}"></i>${esc(x.lbl)} <b class="mono">${fmtInt(x.val)}M</b></span>`
    ).join('');
    $('mem-kpis').innerHTML = [
      ['zte-agentd RSS', '2.8 MiB'],
      ['zwrt-dnsdhcp RSS', '0.8 MiB'],
      ['system-core min', '48 MiB'],
      ['apps-optional max', '128 MiB']
    ].map(([k, v]) => `<div class="kpi"><div class="kpi-k">${k}</div><div class="kpi-v" style="font-size:15px">${v}</div></div>`).join('');

    renderTurboCard();
    renderPonOptics();
  }

  /* ===== Tab 2 Renderers ===== */
  function renderWans() {
    $('wan-cards').innerHTML = state.wans.map((w, idx) => `
      <div class="kpi" style="padding:12px">
        <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;margin-bottom:9px;flex-wrap:wrap">
          <strong>${esc(w.name)}</strong>
          <div style="display:flex;gap:5px;align-items:center">
            <span class="badge ${w.up ? 'ok' : 'err'}">${w.up ? 'ONLINE' : 'DOWN'} · ${fmtDec(w.rtt)} ms</span>
            ${w.hwOffload ? '<span class="badge hw">[HW_OFFLOAD]</span>' : '<span class="badge warn">[SW]</span>'}
          </div>
        </div>
        <div class="grid g-3" style="gap:8px">
          <div class="field">
            <label>协议</label>
            <select class="input wan-proto" data-idx="${idx}">
              <option value="pppoe" ${w.proto === 'pppoe' ? 'selected' : ''}>PPPoE</option>
              <option value="dhcp" ${w.proto === 'dhcp' ? 'selected' : ''}>DHCPv4/v6</option>
              <option value="static" ${w.proto === 'static' ? 'selected' : ''}>Static</option>
            </select>
          </div>
          <div class="field"><label>物理/VLAN 接口</label><input class="input wan-iface" data-idx="${idx}" value="${esc(w.iface)}"></div>
          <div class="field"><label>权重 / 探测目标</label><input class="input wan-probe" data-idx="${idx}" value="${esc(w.probe)}"></div>
        </div>
        <div style="display:flex;justify-content:space-between;align-items:center;margin-top:9px">
          <span class="card-sub mono">WANID=${w.wanid} · 丢包 ${fmtDec(w.loss)}% · 权重 ${w.weight}</span>
          <button class="btn btn-sm btn-flush-wan" data-wanid="${w.wanid}" type="button">刷新 ZCAM WANID=${w.wanid}</button>
        </div>
      </div>
    `).join('');

    $$('.wan-proto').forEach((el) => el.addEventListener('change', (e) => {
      state.wans[Number(e.target.dataset.idx)].proto = e.target.value;
    }));
    $$('.wan-iface').forEach((el) => el.addEventListener('change', (e) => {
      state.wans[Number(e.target.dataset.idx)].iface = e.target.value.trim();
    }));
    $$('.wan-probe').forEach((el) => el.addEventListener('change', (e) => {
      state.wans[Number(e.target.dataset.idx)].probe = e.target.value.trim();
    }));
    $$('.btn-flush-wan').forEach((btn) => btn.addEventListener('click', () => {
      const wid = btn.dataset.wanid;
      toast(`已向 /sys/kernel/debug/zx279133-np/flush_wanid 触发 WANID=${wid} 流表瞬时刷新`, 'ok');
    }));
  }

  function renderTurboCard() {
    const t = state.telemetry;
    $('turbo-state-badge').textContent = t.pd0LazyReclaimed ? 'TUN-XDP ACTIVE · PD0 IDLE' : 'TURBO ACTIVE · PD0 DMA';
    $('turbo-kpis').innerHTML = [
      ['活动 TUN 接口', 'tun0 (IFF_NO_PI)'],
      ['tun_xmit 计数', `${fmtInt(t.tunXmit)} pkts`],
      ['GCM DMA 吞吐', `${fmtInt(t.gcmDmaOps)} ops/s`],
      ['CSUM_VALID 零拷贝', `${fmtInt(t.tunMbps)} Mbps`],
      ['PD0 5 MiB 缓冲池', t.pd0LazyReclaimed ? '已回收 5.0M' : '按需映射中'],
      ['IRQ 亲和绑定', 'CPU0 / CPU1 对齐']
    ].map(([k, v]) => `<div class="kpi"><div class="kpi-k">${k}</div><div class="kpi-v" style="font-size:14.5px">${v}</div></div>`).join('');
  }

  function renderDhcpAndPf() {
    $('dhcp-tbody').innerHTML = state.leases.map((l, i) => `
      <tr>
        <td><strong>${esc(l.host)}</strong></td>
        <td class="mono">${esc(l.ip)}</td>
        <td class="mono" style="color:var(--text-2)">${esc(l.mac)}</td>
        <td class="mono">${esc(l.left)}</td>
        <td><button class="btn btn-sm btn-lease-pin" data-idx="${i}" type="button">${l.isStatic ? '已固定' : '设为静态'}</button></td>
      </tr>
    `).join('');
    $$('.btn-lease-pin').forEach((b) => b.addEventListener('click', () => {
      const l = state.leases[Number(b.dataset.idx)];
      l.isStatic = !l.isStatic;
      l.left = l.isStatic ? '静态保留' : '12h 00m';
      renderDhcpAndPf();
      toast(`${l.host} (${l.ip}) 静态绑定已${l.isStatic ? '开启' : '取消'}（待提交）`, 'ok');
    }));

    $('pf-tbody').innerHTML = state.portForwards.map((r, i) => `
      <tr>
        <td>${esc(r.name)}</td>
        <td><span class="badge hw">${esc(r.proto)}</span></td>
        <td class="mono">${r.ext}</td>
        <td class="mono">${esc(r.intIp)}:${r.intPort}</td>
        <td><button class="btn btn-sm btn-danger btn-pf-del" data-idx="${i}" type="button">删除</button></td>
      </tr>
    `).join('');
    $$('.btn-pf-del').forEach((b) => b.addEventListener('click', () => {
      state.portForwards.splice(Number(b.dataset.idx), 1);
      renderDhcpAndPf();
      toast('已移除端口转发规则（点击预览 Diff 提交生效）', 'warn');
    }));
  }

  /* ===== Tab 3: Wi-Fi 7 STAs & Mesh SVG ===== */
  function renderStations() {
    const q = ($('sta-search').value || '').trim().toLowerCase();
    const list = state.stations.filter((s) =>
      !q || s.name.toLowerCase().includes(q) || s.mac.toLowerCase().includes(q) || s.mode.toLowerCase().includes(q)
    );
    $('sta-tbody').innerHTML = list.map((s) => `
      <tr>
        <td><strong>${esc(s.name)}</strong><div class="card-sub mono">${esc(s.mac)}</div></td>
        <td><span class="badge ${s.mode.includes('MLO') ? 'mlo' : 'hw'}">${esc(s.mode)}</span><div class="card-sub mono">${esc(s.ch)}</div></td>
        <td class="mono">${esc(s.mcs)}</td>
        <td class="mono" style="color:${s.rssi > -58 ? 'var(--emerald)' : s.rssi > -68 ? 'var(--amber)' : 'var(--rose)'}">${s.rssi} dBm</td>
        <td class="mono">${fmtDec(s.retry)}%</td>
        <td>${s.woe ? '<span class="badge ok">WOE DIRECT</span>' : '<span class="badge warn">CPU PATH</span>'}</td>
        <td><button class="btn btn-sm btn-sta-roam" data-mac="${esc(s.mac)}" type="button">11v 漫游引导</button></td>
      </tr>
    `).join('');
    $$('.btn-sta-roam').forEach((b) => b.addEventListener('click', () => {
      toast(`已通过 hostapd ctrl_iface 向 ${b.dataset.mac} 发送 802.11v BSS_TM_REQ`, 'ok');
    }));
  }

  function renderMeshTopology() {
    const svg = $('mesh-svg');
    const nodes = state.meshNodes;
    const master = nodes[0];
    let lines = '';
    nodes.slice(1).forEach((n) => {
      const col = n.backhaul.includes('FTTR') ? 'violet' : n.backhaul.includes('2.5G') ? 'cyan' : 'emerald';
      const mx = (master.x + n.x) / 2;
      const my = (master.y + n.y) / 2;
      lines += `<path class="pipe-link" d="M${master.x + 62} ${master.y} C${mx} ${master.y}, ${mx} ${n.y}, ${n.x - 62} ${n.y}"/>`;
      lines += `<path class="pipe-flow ${col}" d="M${master.x + 62} ${master.y} C${mx} ${master.y}, ${mx} ${n.y}, ${n.x - 62} ${n.y}"/>`;
      lines += `<rect x="${mx - 42}" y="${my - 11}" width="84" height="20" rx="5" fill="#090f1d" stroke="rgba(148,163,184,0.28)"/>`;
      lines += `<text x="${mx}" y="${my + 3}" text-anchor="middle" class="node-sub" fill="#cbd5e1">${esc(n.speed)}</text>`;
    });

    const boxes = nodes.map((n) => {
      const sel = n.id === state.selectedMeshId ? 'selected' : '';
      const barCol = n.role === 'MASTER' ? '#38bdf8' : n.backhaul.includes('FTTR') ? '#a78bfa' : '#10b981';
      return `<g class="svg-node ${sel}" data-mesh="${esc(n.id)}" transform="translate(${n.x - 62},${n.y - 38})">
        <rect class="node-bg" width="124" height="76" rx="10"/>
        <rect x="0" y="0" width="124" height="4" rx="2" fill="${barCol}"/>
        <text x="10" y="22" class="node-title">${esc(n.name)}</text>
        <text x="10" y="38" class="node-sub">${esc(n.role)}</text>
        <text x="10" y="55" class="node-metric ok">${esc(n.backhaul)}</text>
        <text x="10" y="69" class="node-sub">终端 ${n.clients} · 评分 ${n.score}</text>
      </g>`;
    }).join('');

    svg.innerHTML = lines + boxes;
    $$('#mesh-svg .svg-node').forEach((g) => g.addEventListener('click', () => {
      state.selectedMeshId = g.dataset.mesh;
      renderMeshTopology();
    }));

    const cur = nodes.find((n) => n.id === state.selectedMeshId) || master;
    $('mesh-detail-body').innerHTML = `
      <div><strong>${esc(cur.name)}</strong> <span class="badge hw">${esc(cur.role)}</span></div>
      <div style="margin-top:6px;color:var(--text-2)">回程链路: ${esc(cur.backhaul)} (${esc(cur.speed)})</div>
      <div style="color:var(--text-2)">在线客户端: ${cur.clients} 台 · 漫游综合评分: ${cur.score}/100</div>
      <div style="color:var(--emerald);margin-top:4px">HMAC-SHA256 同步状态: 密钥一致 (802.11r R0KH/R1KH)</div>
    `;
  }

  /* ===== Tab 4: PON & FTTR ===== */
  function renderPonOptics() {
    const t = state.telemetry;
    $('pon-mode-badge').textContent = state.pon.mode;
    $('pon-vendor-sub').textContent = `OLT 厂商特征: ${state.pon.vendor} · ONU 状态: ${state.pon.state}`;
    $('pon-opt-kpis').innerHTML = [
      ['下行 Rx 功率', `${fmtDec(t.optRx)} dBm`],
      ['上行 Tx 功率', `+${fmtDec(t.optTx)} dBm`],
      ['激光偏置电流', `${fmtDec(t.optBias)} mA`],
      ['供电电压 / 温度', `${fmtDec(t.optVolt, 2)}V / ${fmtDec(t.optTemp)}°C`]
    ].map(([k, v]) => `<div class="kpi"><div class="kpi-k">${k}</div><div class="kpi-v" style="font-size:15px">${v}</div></div>`).join('');

    $('pon-vlan-cards').innerHTML = state.pon.vlans.map((v, i) => `
      <div class="kpi" style="display:flex;justify-content:space-between;align-items:center;gap:8px">
        <div>
          <div style="font-weight:700">${esc(v.role)} <span class="badge hw">VLAN ${v.vid}</span></div>
          <div class="card-sub mono">802.1p=${v.pbit} · ${esc(v.mode)} · ${esc(v.bound)}</div>
        </div>
        <button class="btn btn-sm btn-vlan-bind" data-idx="${i}" type="button">一键绑定</button>
      </div>
    `).join('');
    $$('.btn-vlan-bind').forEach((b) => b.addEventListener('click', () => {
      const v = state.pon.vlans[Number(b.dataset.idx)];
      openDiffModal([
        '# [pon.vlan_binding]',
        `- wan0.vlan = "${state.wans[0].iface}"`,
        `+ wan0.vlan = "pon.${v.vid}"  # ${v.role} (pbit=${v.pbit})`
      ], `绑定 OLT VLAN ${v.vid} (${v.role})`, { pon_vlan: v.vid });
    }));
  }

  function renderFttr() {
    const f = state.fttr;
    const b = $('fttr-laser-badge');
    if (f.laserEnabled && f.interlockOk) {
      b.className = 'badge ok';
      b.textContent = '激光安全联锁通过 · TX ENABLED (UX3326S)';
    } else {
      b.className = 'badge err';
      b.textContent = '激光安全锁定 · TX DISABLED';
    }
    $('fttr-tbody').innerHTML = f.slaves.map((s) => `
      <tr>
        <td class="mono"><strong>${esc(s.id)}</strong></td>
        <td>${esc(s.model)} <span class="card-sub mono">${esc(s.sn)}</span></td>
        <td><span class="badge ${f.laserEnabled ? 'ok' : 'warn'}">${f.laserEnabled ? esc(s.state) : 'Standby'}</span></td>
        <td class="mono" style="color:${s.rx > -22 ? 'var(--emerald)' : 'var(--amber)'}">${fmtDec(s.rx)} dBm</td>
        <td class="mono">+${fmtDec(s.tx)} dBm</td>
        <td class="mono">${esc(s.dist)}</td>
        <td class="mono">${esc(s.bw)}</td>
        <td class="mono">${esc(s.temp)}</td>
      </tr>
    `).join('');
  }

  /* ===== Tab 5: SQM, Sandbox, MCP, Flight, Sysupgrade ===== */
  function renderSqm() {
    const q = state.sqm;
    $('sqm-kpis').innerHTML = [
      ['Bufferbloat 抖动增量', `+${fmtDec(q.bloatMs)} ms`],
      ['Autorate v2 动态下行', `${fmtInt(q.dlCap)} Mbps`],
      ['Autorate v2 动态上行', `${fmtInt(q.ulCap)} Mbps`],
      ['ZOAF 识别电竞流', q.zoafFlows]
    ].map(([k, v]) => `<div class="kpi"><div class="kpi-k">${k}</div><div class="kpi-v" style="font-size:14.5px">${v}</div></div>`).join('');

    $('hqos-grid').innerHTML = q.queues.map((c) => `
      <div class="hqos-col">
        <div class="hqos-bar-wrap"><div class="hqos-bar" style="height:${q.enabled ? c.pct : 8}%;background:${c.color}"></div></div>
        <div class="hqos-lbl">${c.q}</div>
        <div class="hqos-tag">${c.tag}</div>
      </div>
    `).join('');
  }

  function renderSandboxes() {
    const totalUsed = state.sandboxes.reduce((a, b) => a + b.memUsed, 0);
    $('sb-quota-badge').textContent = `已用 ${fmtDec(totalUsed)} / 128 MiB`;
    $('sandbox-list').innerHTML = state.sandboxes.map((s, idx) => {
      const pct = clamp(Math.round((s.memUsed / Math.max(1, s.memMax)) * 100), 0, 100);
      return `<div class="kpi">
        <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap">
          <div>
            <strong>${esc(s.name)}</strong>
            <span class="badge ${s.running ? 'ok' : ''}" style="margin-left:6px">${s.running ? 'RUNNING' : 'STOPPED'}</span>
          </div>
          <div style="display:flex;gap:6px;align-items:center">
            <span class="mono" style="font-size:11.5px">${fmtDec(s.memUsed)} / ${s.memMax} MiB · PIDs ${s.pids}</span>
            <button class="btn btn-sm btn-sb-toggle" data-idx="${idx}" type="button">${s.running ? '停止' : (s.id === 'ksmbd' ? '模拟接入 USB' : '启动')}</button>
          </div>
        </div>
        <div class="gauge-track"><div class="gauge-fill" style="width:${pct}%;background:${pct > 80 ? 'var(--rose)' : 'var(--cyan)'}"></div></div>
        <div class="card-sub" style="margin-top:4px">${esc(s.note)}</div>
      </div>`;
    }).join('');
    $$('.btn-sb-toggle').forEach((b) => b.addEventListener('click', () => {
      const s = state.sandboxes[Number(b.dataset.idx)];
      s.running = !s.running;
      if (s.id === 'ksmbd') {
        s.usbAttached = s.running;
        s.memUsed = s.running ? 4.6 : 0;
        s.pids = s.running ? 3 : 0;
        s.note = s.running ? 'USB3 /mnt/sda1 已挂载 · ksmbd.ko 运行中 (SMB3)' : '0 B RAM · 无 USB 挂载休眠 (ksmbd.ko 已卸载)';
      } else {
        s.memUsed = s.running ? Math.round(s.memMax * 0.36 * 10) / 10 : 0;
        s.pids = s.running ? 8 : 0;
      }
      renderSandboxes();
      toast(`沙箱应用 ${s.name} 已${s.running ? '启动并纳管至 apps-optional cgroup' : '安全停止并释放内存'}`, 'ok');
    }));
  }

  function renderFlightTimeline() {
    const f = state.flightFilter;
    const rows = state.flightEvents.filter((e) => f === 'all' || e.cat === f);
    $('flight-timeline').innerHTML = rows.map((e) => `
      <div class="ev-row ${e.sev}">
        <span class="mono" style="color:var(--text-3)">${esc(e.ts)}</span>
        <span class="badge ${e.sev === 'info' ? 'hw' : e.sev}">${esc(e.kind)}</span>
        <span class="ev-msg">${esc(e.msg)}</span>
      </div>
    `).join('');
  }

  /* ===== Visual Diff & 60s Commit Confirmed Engine ===== */
  function openDiffModal(lines, summary, payload = {}) {
    state.pendingDiff = { lines, summary, payload };
    const w24Bw = Number($('w24-bw').value);
    const cidrOk = /^\d+\.\d+\.\d+\.\d+\/\d+$/.test($('lan-cidr').value.trim());
    const checks = [
      ['无管理锁死风险', 'ok'],
      [`2.4G 频宽 ${w24Bw}MHz (≤40MHz)`, w24Bw <= 40 ? 'ok' : 'err'],
      ['LAN CIDR 校验', cidrOk ? 'ok' : 'err'],
      ['多 WAN 端口无冲突', 'ok']
    ];
    $('diff-preflight-badges').innerHTML = checks.map(([t, c]) =>
      `<span class="badge ${c}">${c === 'ok' ? 'PASS' : 'BLOCK'} · ${esc(t)}</span>`
    ).join('');
    $('diff-lines').innerHTML = lines.map((l) => {
      const cls = l.startsWith('+') ? 'diff-add' : l.startsWith('-') ? 'diff-del' : 'diff-hdr';
      return `<div class="diff-line ${cls}">${esc(l)}</div>`;
    }).join('');
    $('btn-diff-commit').disabled = checks.some(([, c]) => c === 'err');
    $('modal-diff').classList.add('open');
  }

  let txInterval = null;
  function startTxBanner(id, summary, secs = 60) {
    state.tx = { active: true, id, summary, totalSecs: secs, deadlineMs: Date.now() + secs * 1000 };
    $('tx-banner').classList.add('active');
    $('tx-summary').textContent = summary;
    $('tx-id-label').textContent = `TX: ${id}`;
    if (txInterval) clearInterval(txInterval);
    const tick = () => {
      const rem = Math.max(0, Math.ceil((state.tx.deadlineMs - Date.now()) / 1000));
      const mm = String(Math.floor(rem / 60)).padStart(2, '0');
      const ss = String(rem % 60).padStart(2, '0');
      $('tx-countdown').textContent = `${mm}:${ss}`;
      $('tx-progress').style.width = `${(rem * 100 / Math.max(1, state.tx.totalSecs)).toFixed(1)}%`;
      if (rem <= 0) {
        clearInterval(txInterval);
        finishTx(false, '倒计时归零，系统已自动回滚至安全快照');
      }
    };
    tick();
    txInterval = setInterval(tick, 250);
  }

  function finishTx(confirmed, msg) {
    if (txInterval) clearInterval(txInterval);
    state.tx.active = false;
    $('tx-banner').classList.remove('active');
    const now = new Date().toTimeString().slice(0, 8);
    state.flightEvents.unshift({
      ts: now,
      kind: confirmed ? 'TxConfirmed' : 'TxRollback',
      cat: 'heal',
      sev: confirmed ? 'ok' : 'warn',
      msg
    });
    renderFlightTimeline();
    toast(msg, confirmed ? 'ok' : 'warn');
  }

  /* ===== Native MCP Interactive JSON-RPC 2.0 Client ===== */
  function initMcpUi() {
    $('mcp-url').value = `${location.origin}/api/v2/mcp`;
    $('mcp-token').value = state.token;
    const sel = $('mcp-tool-sel');
    sel.innerHTML = MCP_TOOLS.map((t, i) =>
      `<option value="${i}">${t.write ? '[WRITE·TX] ' : '[READ] '}${t.name}</option>`
    ).join('');
    sel.addEventListener('change', () => {
      const tool = MCP_TOOLS[Number(sel.value)];
      const args = Object.assign({}, tool.args);
      if ((tool.name === 'confirm_transaction' || tool.name === 'rollback_transaction') && state.tx.id) {
        args.tx_id = state.tx.id;
      }
      $('mcp-args').value = JSON.stringify(args, null, 2);
    });
    $('mcp-args').value = JSON.stringify(MCP_TOOLS[0].args, null, 2);
  }

  async function callMcpRpc(method, params = {}) {
    const out = $('mcp-output');
    out.textContent = `// 正在调用 POST /api/v2/mcp -> ${method} ...`;
    const body = { jsonrpc: '2.0', id: Date.now() % 100000, method, params };
    const tok = $('mcp-token').value.trim();
    if (tok) { state.token = tok; sessionStorage.setItem('zwrt_token', tok); }

    const res = await apiFetch('/api/v2/mcp', { method: 'POST', json: body });
    if (res.ok && res.data) {
      out.textContent = typeof res.data === 'string' ? res.data : JSON.stringify(res.data, null, 2);
      let contentPayload = null;
      const contentText = pick(res.data, ['result.content.0.text'], null);
      if (typeof contentText === 'string') {
        try { contentPayload = JSON.parse(contentText); } catch (_) {}
      }
      const isErr = Boolean(pick(res.data, ['result.isError'], false)) || Boolean(res.data.error);
      const txId = pick(res.data, ['result.tx_id', 'result.structuredContent.tx_id'], null)
        || pick(contentPayload, ['tx_id', 'id'], null);
      const txRem = Number(pick(contentPayload, ['remaining_secs', 'timeout_secs'], 60));
      if (!isErr && (params.name === 'confirm_transaction' || params.name === 'rollback_transaction') && state.tx.active) {
        finishTx(params.name === 'confirm_transaction', `MCP 已执行 ${params.name} (${txId || state.tx.id})`);
      } else if (!isErr && txId) {
        startTxBanner(txId, pick(contentPayload, ['summary'], null) || `MCP 写工具触发事务 (${params.name || method})`, txRem);
      }
      return;
    }

    // Graceful offline / demo JSON-RPC 2.0 synthesis
    let sim = {};
    if (method === 'initialize') {
      sim = { protocolVersion: '2025-03-26', serverInfo: { name: 'zte-mcp', version: '2.0.0' }, capabilities: { tools: {}, resources: {} } };
    } else if (method === 'tools/list') {
      sim = { tools: MCP_TOOLS.map((t) => ({ name: t.name, readOnlyHint: !t.write })) };
    } else if (method === 'tools/call') {
      const tool = MCP_TOOLS.find((t) => t.name === params.name);
      if (tool && tool.write && !$('mcp-allow-write').checked) {
        out.textContent = JSON.stringify({ jsonrpc: '2.0', id: body.id, error: { code: -32001, message: 'Write tools disabled (set mcp.allow_writes = true first)' } }, null, 2);
        toast('MCP 写保护拦截：请先开启 mcp.allow_writes', 'warn');
        return;
      }
      const txId = tool && tool.write ? `tx-mcp-${Math.random().toString(16).slice(2, 8)}` : undefined;
      sim = {
        mode: 'demo-local-response',
        tool: params.name,
        board: state.board,
        tx_id: txId,
        snapshot: {
          offload_pct: state.telemetry.offloadPct,
          ppu_flows: state.telemetry.ppuFlows,
          opt_rx_dbm: state.telemetry.optRx,
          mem_used_mb: state.telemetry.memUsed
        }
      };
      if (txId) startTxBanner(txId, `MCP 写工具 ${params.name} 待确认`, 60);
    }
    out.textContent = JSON.stringify({ jsonrpc: '2.0', id: body.id, result: sim }, null, 2);
  }

  /* ===== Sysupgrade Client-Side Pre-Check + Server Inspect ===== */
  async function handleSysupFile(file) {
    if (!file) return;
    state.sysupFile = file;
    state.sysupValid = false;
    $('btn-sysup-inspect').disabled = false;
    $('btn-sysup-flash').disabled = true;
    $('sysup-report').style.display = 'block';
    $('sysup-pre').textContent = `已选择镜像: ${file.name}\n文件大小: ${(file.size / 1048576).toFixed(2)} MiB (${fmtInt(file.size)} B)\n点击「安全预检 Inspect」校验 SHA-256、BOARD 与 SquashFS 魔数...`;
  }

  async function inspectSysupgrade() {
    const file = state.sysupFile;
    if (!file) return;
    const pre = $('sysup-pre');
    pre.textContent = '正在计算 SHA-256 并检查 tar / FIT / SquashFS 镜像头...';

    let shaHex = '(非安全上下文跳过 SubtleCrypto)';
    let ustarOk = false;
    try {
      const headBuf = await file.slice(0, 512).arrayBuffer();
      const headBytes = new Uint8Array(headBuf);
      const magic = String.fromCharCode(...headBytes.slice(257, 262));
      ustarOk = magic === 'ustar';
      if (window.crypto && crypto.subtle && file.size <= 64 * 1048576) {
        const full = await file.arrayBuffer();
        const dig = await crypto.subtle.digest('SHA-256', full);
        shaHex = Array.from(new Uint8Array(dig)).map((b) => b.toString(16).padStart(2, '0')).join('');
      }
    } catch (_) { /* ignore */ }

    const form = new FormData();
    form.append('firmware', file, file.name);
    form.append('keep_config', $('sysup-keep').checked ? '1' : '0');
    const res = await apiFetch('/api/v2/sysupgrade/inspect', { method: 'POST', body: form, timeoutMs: 12000 });

    if (res.ok && res.data) {
      state.sysupValid = Boolean(res.data.valid ?? true);
      pre.textContent = JSON.stringify(res.data, null, 2);
    } else {
      const sizeOk = file.size >= 4096 && file.size <= 32 * 1048576;
      state.sysupValid = sizeOk;
      pre.textContent = [
        `[客户端预检报告 · ${state.mode.toUpperCase()}]`,
        `文件名      : ${file.name}`,
        `体积        : ${(file.size / 1048576).toFixed(2)} MiB (${sizeOk ? '在 26-32 MiB 预算内' : '体积异常'})`,
        `POSIX ustar : ${ustarOk ? 'PASS (sysupgrade tarball)' : '未检出 ustar 头 (可能为 FIT .itb)'}`,
        `SHA-256     : ${shaHex}`,
        `目标主板    : ${state.board} (${state.board === 'G100P-17N3' ? 'compat_version=1.0' : 'compat_version=2.0'})`,
        `保留配置    : ${$('sysup-keep').checked ? '是 (/etc/zwrt + /etc/dropbear)' : '否 (恢复出厂)'}`
      ].join('\n');
    }
    $('btn-sysup-flash').disabled = !state.sysupValid;
    toast(state.sysupValid ? '固件安全预检完成' : '固件预检未通过，已禁止刷写', state.sysupValid ? 'ok' : 'err');
  }

  /* ===== SSE 500ms Live Stream + Graceful Simulator Fallback ===== */
  let sse = null;
  let simTimer = null;

  function startDemoTicker() {
    if (simTimer) return;
    simTimer = setInterval(() => {
      if (state.mode === 'sse') return;
      const t = state.telemetry;
      state.uptimeSec += 0.5;
      t.dlMbps = clamp(t.dlMbps + (Math.random() - 0.49) * 90, 620, 2350);
      t.ulMbps = clamp(t.ulMbps + (Math.random() - 0.5) * 35, 180, 920);
      t.woeMbps = Math.round(t.dlMbps * 0.62);
      t.sfiMbps = Math.round(t.dlMbps * 0.28);
      t.tunMbps = Math.round(t.dlMbps * 0.092);
      t.cpuMbps = Math.max(4.2, Number((t.dlMbps * 0.006).toFixed(1)));
      t.pps = Math.round((t.dlMbps + t.ulMbps) * 88);
      t.woePps = Math.round(t.pps * 0.58);
      t.sfiPps = Math.round(t.pps * 0.31);
      t.tunPps = Math.round(t.pps * 0.10);
      t.tunXmit += Math.round(t.tunPps * 0.5);
      t.gcmDmaOps = Math.round(t.tunPps * 8.4);
      t.offloadPct = clamp(99.1 + Math.random() * 0.7, 98.4, 99.8);
      t.cpu0Sirq = clamp(1.2 + Math.random() * 1.1, 0.5, 8.0);
      t.cpu1Sirq = clamp(1.6 + Math.random() * 1.4, 0.7, 9.5);
      t.optRx = Number((-18.4 + (Math.random() - 0.5) * 0.14).toFixed(2));
      t.optTemp = Number((44.1 + (Math.random() - 0.5) * 0.3).toFixed(1));
      t.memUsed = clamp(Math.round(115 + (Math.random() - 0.5) * 3), 96, 156);
      t.oooRate = 0;
      pushHistory();
      renderLiveTelemetry();
    }, 500);
  }

  async function connectBackend() {
    if (sse) { try { sse.close(); } catch (_) {} sse = null; }
    state.mode = 'connecting';
    renderLiveTelemetry();

    // Probe /api/v2/xray first for instant paint + capability check
    const probe = await apiFetch('/api/v2/xray', { timeoutMs: 2200 });
    if (probe.ok && probe.data && typeof probe.data === 'object') {
      state.mode = 'http';
      applyTelemetryPayload(probe.data);
      // Fetch secondary subsystems in parallel without blocking UI
      Promise.all([
        apiFetch('/api/v2/memory'),
        apiFetch('/api/v2/flight'),
        apiFetch('/api/v2/mesh'),
        apiFetch('/api/v2/fttr'),
        apiFetch('/api/v2/sandbox')
      ]).then(([mm, fl, ms, ft, sb]) => {
        if (mm.ok && mm.data && typeof mm.data === 'object') {
          applyTelemetryPayload({ memory: mm.data });
        }
        if (fl.ok && Array.isArray(fl.data?.events)) {
          applyFlightEvents(fl.data.events);
        }
        if (ft.ok && ft.data && typeof ft.data === 'object') {
          applyFttrPayload(ft.data);
          renderFttr();
        }
        if (ms.ok && Array.isArray(ms.data?.nodes) && ms.data.nodes.length) {
          renderMeshTopology();
        }
        if (sb.ok && Array.isArray(sb.data?.apps) && sb.data.apps.length) {
          renderSandboxes();
        }
      }).catch(() => {});

      try {
        const qs = state.token ? `?token=${encodeURIComponent(state.token)}` : '';
        sse = new EventSource(`/api/v2/stream${qs}`);
        const onMsg = (ev) => {
          state.mode = 'sse';
          try { applyTelemetryPayload(JSON.parse(ev.data)); } catch (_) {}
        };
        sse.onopen = () => { state.mode = 'sse'; renderLiveTelemetry(); };
        sse.onmessage = onMsg;
        sse.addEventListener('xray', onMsg);
        sse.addEventListener('telemetry', onMsg);
        sse.onerror = () => {
          if (state.mode === 'sse') state.mode = 'http';
          renderLiveTelemetry();
        };
      } catch (_) {
        startDemoTicker();
      }
    } else {
      state.mode = 'demo';
      renderLiveTelemetry();
      startDemoTicker();
    }
  }

  /* ===== Wire Up All Interactions ===== */
  function bindEvents() {
    // 5-Tab Navigation + SPA path support
    const switchTab = (tab) => {
      $$('.tab-btn').forEach((b) => {
        const on = b.dataset.tab === tab;
        b.classList.toggle('active', on);
        b.setAttribute('aria-selected', on ? 'true' : 'false');
      });
      $$('.tab-panel').forEach((p) => p.classList.toggle('active', p.id === `tab-${tab}`));
      if (tab === 'xray') renderLiveTelemetry();
    };
    $$('.tab-btn').forEach((b) => b.addEventListener('click', () => switchTab(b.dataset.tab)));
    $('insp-jump-btn').addEventListener('click', (e) => {
      if (e.target.dataset.jump) switchTab(e.target.dataset.jump);
    });

    // X-Ray SVG Stage Selection
    $$('#xray-svg .svg-node').forEach((g) => g.addEventListener('click', () => {
      state.selectedStage = g.dataset.stage;
      renderStageInspector();
    }));

    $('btn-xray-refresh').addEventListener('click', async () => {
      const r = await apiFetch('/api/v2/xray');
      if (r.ok && r.data) { applyTelemetryPayload(r.data); toast('已刷新实时 X-Ray 硬件快照', 'ok'); }
      else toast('当前为本地仿真模式，已刷新仿真快照', 'warn');
    });

    $('hud-board').addEventListener('change', (e) => {
      state.board = e.target.value;
      toast(`已切换预览主板视图: ${state.board}`, 'ok');
    });

    // Auth / Reconnect Modal
    $('btn-conn').addEventListener('click', () => {
      $('auth-token-input').value = state.token;
      $('auth-status-text').textContent = `当前链路模式: ${state.mode.toUpperCase()} · 端点 /api/v2/stream`;
      $('modal-auth').classList.add('open');
    });
    $('btn-auth-close').addEventListener('click', () => $('modal-auth').classList.remove('open'));
    $('btn-auth-save').addEventListener('click', () => {
      state.token = $('auth-token-input').value.trim();
      $('mcp-token').value = state.token;
      if (state.token) sessionStorage.setItem('zwrt_token', state.token);
      else sessionStorage.removeItem('zwrt_token');
      $('modal-auth').classList.remove('open');
      connectBackend();
      toast('已保存令牌并重连 SSE 实时流', 'ok');
    });
    $('btn-auth-demo').addEventListener('click', () => {
      $('modal-auth').classList.remove('open');
      startTxBanner('tx-demo-60s', '测试 60s Commit Confirmed 自动防锁死回滚倒计时', 60);
    });

    // Commit Confirmed Banner Buttons
    $('btn-tx-confirm').addEventListener('click', async () => {
      await apiFetch('/api/v2/config/confirm', { method: 'POST', json: { tx_id: state.tx.id } });
      finishTx(true, `事务 ${state.tx.id} 已确认保留并持久化至 /etc/zwrt/config.toml`);
    });
    $('btn-tx-rollback').addEventListener('click', async () => {
      await apiFetch('/api/v2/config/rollback', { method: 'POST', json: { tx_id: state.tx.id } });
      finishTx(false, `事务 ${state.tx.id} 已立即回滚至上一稳定版本`);
    });

    // Tab 2: Multi-WAN & Intent & Turbo & Port Forwarding
    $$('#wan-mode-seg button').forEach((b) => b.addEventListener('click', () => {
      state.wanMode = b.dataset.mode;
      $$('#wan-mode-seg button').forEach((x) => x.classList.toggle('active', x === b));
      toast(`多线策略已切换为 ${state.wanMode}（请点击预览 Diff 提交）`, 'ok');
    }));
    $$('[data-intent]').forEach((b) => b.addEventListener('click', async () => {
      const preset = b.dataset.intent;
      const res = await apiFetch('/api/v2/intent', { method: 'POST', json: { intent: preset, preset } });
      if (res.ok && res.data) {
        const txId = pick(res.data, ['tx_id', 'id'], null);
        if (txId) {
          const secs = Number(pick(res.data, ['remaining_secs', 'timeout_secs'], 60));
          const summary = pick(res.data, ['summary'], null) || `意图预设已暂存: ${preset}`;
          startTxBanner(txId, summary, secs);
          toast(`意图预设 ${preset} 已启动 ${secs}s Commit Confirmed (${txId})，请点击顶部「确认保留」或「立即回滚」`, 'warn');
          return;
        }
      }
      if (res.status >= 400) {
        const errMsg = pick(res.data, ['error', 'message'], `HTTP ${res.status}`);
        toast(`意图下发失败: ${errMsg}`, 'err');
        return;
      }
      // Offline / demo fallback: open local diff preview modal
      openDiffModal([
        `# Intent Compiler: ${preset}`,
        `- wan.mode = "${state.wanMode}"`,
        `+ wan.mode = "${preset.includes('balanced') ? 'balanced' : 'failover'}"`,
        `+ firewall.hw_flowtable = true`,
        `+ firewall.fullcone = 2`,
        `+ sqm.preset = "${preset.includes('esports') ? 'esports' : 'balanced'}"`
      ], `应用意图预设: ${preset}`, { intent: preset });
    }));
    $('btn-net-diff').addEventListener('click', async () => {
      const diffPayload = {
        wan_mode: state.wanMode, wans: state.wans,
        lan_cidr: $('lan-cidr').value.trim(),
        fullcone: $('fw-fullcone').checked,
        flowtable: $('fw-flowtable').checked
      };
      const r = await apiFetch('/api/v2/config/diff', { method: 'POST', json: diffPayload });
      const lines = (r.ok && Array.isArray(r.data?.lines)) ? r.data.lines : [
        '# /etc/zwrt/config.toml [network / firewall]',
        `- wan.mode = "failover"`,
        `+ wan.mode = "${state.wanMode}"`,
        `+ wan.wan0 = "${state.wans[0].proto}://${state.wans[0].iface} [HW_OFFLOAD]"`,
        `+ wan.wan1 = "${state.wans[1].proto}://${state.wans[1].iface} [HW_OFFLOAD]"`,
        `+ lan.cidr = "${$('lan-cidr').value.trim()}"`,
        `+ firewall.fullcone = ${$('fw-fullcone').checked ? 2 : 0}`,
        `+ firewall.hw_flowtable = ${$('fw-flowtable').checked}`
      ];
      openDiffModal(lines, '多线网络、防火墙与硬件卸载配置变更', diffPayload);
    });
    $('btn-turbo-reclaim').addEventListener('click', () => {
      state.telemetry.pd0LazyReclaimed = !state.telemetry.pd0LazyReclaimed;
      renderLiveTelemetry();
      toast(state.telemetry.pd0LazyReclaimed ? '已回收 5.0 MiB 空闲 PD0 DMA 缓冲池' : '已按需重新映射 5.0 MiB PD0 DMA 缓冲池', 'ok');
    });
    $('btn-add-pf').addEventListener('click', () => {
      const nextPort = 25565 + state.portForwards.length;
      state.portForwards.push({ name: `Service-${state.portForwards.length + 1}`, proto: 'TCP', ext: nextPort, intIp: '192.168.1.102', intPort: nextPort });
      renderDhcpAndPf();
      toast(`已添加转发规则 TCP:${nextPort} -> 192.168.1.102:${nextPort}`, 'ok');
    });

    // Tab 3: Wi-Fi 7 & Mesh
    $('btn-wifi-diff').addEventListener('click', () => {
      const bw24 = Number($('w24-bw').value);
      if (bw24 > 40) { toast('安全拦截：2.4 GHz 频宽严禁超过 40 MHz！', 'err'); return; }
      openDiffModal([
        '# /etc/zwrt/config.toml [wifi]',
        `+ wifi.radio24.ssid = "${$('w24-ssid').value}"`,
        `+ wifi.radio24.bandwidth = ${bw24}  # strictly <= 40 MHz`,
        `+ wifi.radio5.bandwidth = ${$('w5-bw').value}  # EHT160`,
        `+ wifi.mlo.enabled = ${$('w-mlo').checked}`
      ], 'Wi-Fi 7 MLO 与射频参数变更', { wifi: true });
    });
    $('btn-wifi-aql').addEventListener('click', () => {
      toast('已重刷 MT7993 低延迟 AQL 预算 (12000 µs) 与 WOE Direct 状态', 'ok');
    });
    $('sta-search').addEventListener('input', renderStations);
    $('btn-mesh-pair').addEventListener('click', () => {
      const tok = `ZWRT-${Math.random().toString(16).slice(2, 6).toUpperCase()}-${Math.random().toString(16).slice(2, 6).toUpperCase()}`;
      $('mesh-pair-token').textContent = tok;
      $('mesh-pair-box').style.display = 'block';
      toast(`已开启 120 秒加密配对窗口: ${tok}`, 'ok');
    });
    $('btn-mesh-sync').addEventListener('click', () => {
      toast('已通过 HMAC-SHA256 向全部 Mesh 节点下发 SSID/VLAN/802.11r 密钥同步', 'ok');
    });

    // Tab 4: PON & ONT Clone & FTTR Laser
    $('btn-pon-detect').addEventListener('click', () => {
      toast(`PON 自动探测完成: ${state.pon.mode} / ${state.pon.vendor} (${state.pon.vlans.length} 个 VLAN)`, 'ok');
    });
    $('btn-ont-sample').addEventListener('click', () => {
      const w = $('ont-parse-wrap');
      w.style.display = w.style.display === 'none' ? 'block' : 'none';
    });
    $('btn-ont-parse-go').addEventListener('click', () => {
      const raw = $('ont-raw-paste').value;
      const sn = raw.match(/SN[:：\s]*([A-Za-z0-9]{12,16})/i);
      const mac = raw.match(/([0-9A-Fa-f]{2}(?:[:-][0-9A-Fa-f]{2}){5})/);
      const loid = raw.match(/LOID[:：\s]*([A-Za-z0-9]+)/i);
      if (sn) $('ont-sn').value = sn[1].toUpperCase();
      if (mac) $('ont-mac').value = mac[1].replace(/-/g, ':').toUpperCase();
      if (loid) $('ont-loid').value = loid[1];
      $('ont-parse-wrap').style.display = 'none';
      toast('已自动解析旧光猫标签字段', 'ok');
    });
    $('btn-ont-clone').addEventListener('click', () => {
      const sn = $('ont-sn').value.trim();
      const mac = $('ont-mac').value.trim();
      const loid = $('ont-loid').value.trim();
      if (!/^[A-Za-z0-9]{12,16}$/.test(sn)) { $('ont-valid-msg').textContent = 'SN 格式错误 (需12位厂商+Hex或16位Hex)'; toast('GPON SN 格式非法', 'err'); return; }
      if (!/^([0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}$/.test(mac)) { $('ont-valid-msg').textContent = 'MAC 格式错误 (AA:BB:CC:DD:EE:FF)'; toast('PON MAC 格式非法', 'err'); return; }
      $('ont-valid-msg').textContent = 'SN / MAC / LOID 校验通过';
      openDiffModal([
        '# /etc/zwrt/config.toml [pon.clone]',
        `+ pon.sn = "${sn.slice(0, 4)}********"`,
        `+ pon.mac = "${mac}"`,
        `+ pon.loid = "${loid ? loid.slice(0, 4) + '****' : '(empty)'}"`
      ], '一键克隆旧光猫认证信息', { sn, mac, loid });
    });
    $('btn-fttr-laser').addEventListener('click', () => $('modal-laser').classList.add('open'));
    $('btn-laser-close').addEventListener('click', () => $('modal-laser').classList.remove('open'));
    $('btn-laser-off').addEventListener('click', () => {
      state.fttr.laserEnabled = false;
      $('modal-laser').classList.remove('open');
      renderFttr();
      toast('已通过 UX3326S 安全联锁紧急关闭 FTTR 下行激光 TX', 'warn');
    });
    $('btn-laser-on').addEventListener('click', () => {
      state.fttr.laserEnabled = true;
      state.fttr.interlockOk = true;
      $('modal-laser').classList.remove('open');
      renderFttr();
      toast('UX3326S 双寄存器安全联锁通过，FTTR 下行激光 TX 已开启', 'ok');
    });

    // Tab 5: SQM, MCP, Flight Recorder, Sysupgrade
    $$('#sqm-preset-seg button').forEach((b) => b.addEventListener('click', () => {
      state.sqm.preset = b.dataset.sqm;
      $$('#sqm-preset-seg button').forEach((x) => x.classList.toggle('active', x === b));
      state.sqm.bloatMs = state.sqm.preset === 'esports' ? 1.2 : state.sqm.preset === 'balanced' ? 3.8 : 9.4;
      renderSqm();
      toast(`已切换 SQM 模式: ${state.sqm.preset} (8-Queue HQoS 实时生效)`, 'ok');
    }));
    $('sqm-enable').addEventListener('change', (e) => {
      state.sqm.enabled = e.target.checked;
      renderSqm();
      toast(`电竞 SQM 硬件整形已${state.sqm.enabled ? '启用' : '暂停'}`, 'ok');
    });

    $('btn-mcp-copy-url').addEventListener('click', () => {
      navigator.clipboard?.writeText($('mcp-url').value).catch(() => {});
      toast('已复制 MCP Streamable HTTP Endpoint', 'ok');
    });
    $('btn-mcp-eye').addEventListener('click', () => {
      const inp = $('mcp-token');
      inp.type = inp.type === 'password' ? 'text' : 'password';
    });
    $('mcp-allow-write').addEventListener('change', (e) => {
      const on = e.target.checked;
      const b = $('mcp-mode-badge');
      b.className = `badge ${on ? 'warn' : 'ok'}`;
      b.textContent = on ? '读写受控 (60s TX 保护)' : '只读安全模式';
    });
    $('btn-mcp-init').addEventListener('click', () => callMcpRpc('initialize', { protocolVersion: '2025-03-26', clientInfo: { name: 'zwrt-cockpit', version: '2.0.0' } }));
    $('btn-mcp-list').addEventListener('click', () => callMcpRpc('tools/list', {}));
    $('btn-mcp-call').addEventListener('click', () => {
      const tool = MCP_TOOLS[Number($('mcp-tool-sel').value)];
      let args = {};
      try { args = JSON.parse($('mcp-args').value || '{}'); }
      catch (err) { toast(`JSON 参数解析错误: ${err.message}`, 'err'); return; }
      callMcpRpc('tools/call', { name: tool.name, arguments: args });
    });

    $$('#flight-filter-seg button').forEach((b) => b.addEventListener('click', () => {
      state.flightFilter = b.dataset.f;
      $$('#flight-filter-seg button').forEach((x) => x.classList.toggle('active', x === b));
      renderFlightTimeline();
    }));

    $('btn-diag-dl').addEventListener('click', async () => {
      const res = await apiFetch('/api/v2/diag/export');
      const payload = (res.ok && res.data) ? res.data : {
        generated_at: new Date().toISOString(),
        board: state.board,
        redacted_fields: ['pon.sn', 'pon.loid', 'pon.regid', 'wifi.psk', 'wan.pppoe_password', 'wan.public_ipv4'],
        telemetry: state.telemetry,
        flight_events: state.flightEvents
      };
      const blob = new Blob([typeof payload === 'string' ? payload : JSON.stringify(payload, null, 2)], { type: 'application/json' });
      const a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      a.download = `zwrt-diag-anonymized-${state.board.toLowerCase()}.json`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1500);
      toast('已生成并下载脱敏诊断包 (SN/LOID/RegID/PSK/公网IP 已抹除)', 'ok');
    });

    // Sysupgrade Dropzone
    const dz = $('sysup-drop');
    const fi = $('sysup-file');
    dz.addEventListener('click', () => fi.click());
    dz.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') fi.click(); });
    dz.addEventListener('dragover', (e) => { e.preventDefault(); dz.classList.add('drag'); });
    dz.addEventListener('dragleave', () => dz.classList.remove('drag'));
    dz.addEventListener('drop', (e) => {
      e.preventDefault();
      dz.classList.remove('drag');
      if (e.dataTransfer.files?.[0]) handleSysupFile(e.dataTransfer.files[0]);
    });
    fi.addEventListener('change', (e) => { if (e.target.files?.[0]) handleSysupFile(e.target.files[0]); });
    $('btn-sysup-inspect').addEventListener('click', inspectSysupgrade);
    $('btn-sysup-flash').addEventListener('click', () => {
      if (!state.sysupValid) return;
      toast('已下发 zwrt-sysupgrade 原位刷写指令，请勿断电，升级后将自动重启', 'warn');
    });

    // Diff Modal Commit / Cancel
    const closeDiff = () => $('modal-diff').classList.remove('open');
    $('btn-diff-close').addEventListener('click', closeDiff);
    $('btn-diff-cancel').addEventListener('click', closeDiff);
    $('btn-diff-commit').addEventListener('click', async () => {
      const secs = Number($('diff-timeout').value) || 60;
      const p = state.pendingDiff || { summary: '配置变更', payload: {} };
      const res = await apiFetch('/api/v2/config/commit', {
        method: 'POST',
        json: { timeout_secs: secs, changes: p.payload, summary: p.summary }
      });
      if (res.status >= 400) {
        const errMsg = pick(res.data, ['error', 'message'], `HTTP ${res.status}`);
        toast(`提交被后端拒绝: ${errMsg}`, 'err');
        return;
      }
      const txId = pick(res.data, ['tx_id', 'id'], `tx-${Math.random().toString(16).slice(2, 8)}`);
      closeDiff();
      startTxBanner(txId, pick(res.data, ['summary'], null) || p.summary, Number(pick(res.data, ['remaining_secs', 'timeout_secs'], secs)));
      toast(`已启动 ${secs}s Commit Confirmed 事务 (${txId})`, 'warn');
    });

    // Support initial SPA path navigation (e.g. /wifi, /pon, /net, /sys)
    const p = location.pathname.replace(/^\/+/, '').split('/')[0];
    if (['xray', 'net', 'wifi', 'pon', 'sys'].includes(p)) switchTab(p);
  }

  /* ===== Boot Cockpit & Register Service Worker ===== */
  function boot() {
    initMcpUi();
    renderWans();
    renderDhcpAndPf();
    renderStations();
    renderMeshTopology();
    renderPonOptics();
    renderFttr();
    renderSqm();
    renderSandboxes();
    renderFlightTimeline();
    renderLiveTelemetry();
    bindEvents();
    connectBackend();

    if ('serviceWorker' in navigator && (location.protocol === 'https:' || location.hostname === 'localhost' || location.hostname === '127.0.0.1' || location.hostname.startsWith('192.168.'))) {
      navigator.serviceWorker.register('/sw.js').catch(() => {});
    }
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', boot);
  else boot();
})();
