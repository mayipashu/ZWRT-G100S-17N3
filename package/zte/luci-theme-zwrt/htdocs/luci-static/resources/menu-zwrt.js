'use strict';
'require baseclass';
'require ui';

var SVG_NS = 'http://www.w3.org/2000/svg';
var THEME_STORAGE_KEY = 'zwrt_theme';

var MENU_ICONS = {
	grid: [
		['rect', { x: 3, y: 3, width: 7, height: 7, rx: 1.7 }],
		['rect', { x: 14, y: 3, width: 7, height: 7, rx: 1.7 }],
		['rect', { x: 3, y: 14, width: 7, height: 7, rx: 1.7 }],
		['rect', { x: 14, y: 14, width: 7, height: 7, rx: 1.7 }]
	],
	pon: [
		['rect', { x: 2, y: 12, width: 20, height: 8, rx: 2.5 }],
		['path', { d: 'M6 12 4 3m14 9 2-9M6 16h.1m3.5 0h.1m5.5 0h3' }]
	],
	activity: [
		['path', { d: 'M1.5 12.5H6L10 3l4.5 18 3.5-8.5h4.5' }]
	],
	world: [
		['circle', { cx: 12, cy: 12, r: 9.5 }],
		['ellipse', { cx: 12, cy: 12, rx: 4.2, ry: 9.5 }],
		['path', { d: 'M3 12h18' }]
	],
	layers: [
		['path', { d: 'm12 2 9 5-9 5-9-5 9-5Z' }],
		['path', { d: 'm3 12 9 5 9-5' }],
		['path', { d: 'm3 17 9 5 9-5' }]
	],
	store: [
		['path', { d: 'M4 11v8.5q0 1.5 1.5 1.5h13q1.5 0 1.5-1.5V11M2 9l3-6h14l3 6a3.4 3.4 0 0 1-6.7.5 3.4 3.4 0 0 1-6.6 0A3.4 3.4 0 0 1 2 9Z' }],
		['path', { d: 'M10 21v-5h4v5' }]
	],
	settings: [
		['circle', { cx: 12, cy: 12, r: 3.2 }],
		['path', { d: 'm9.6 4 .6-2h3.6l.6 2 2.3 1.3 2-.5 1.9 3.1-1.5 1.7v4.8l1.5 1.7-1.9 3.1-2-.5-2.3 1.3-.6 2h-3.6l-.6-2-2.3-1.3-2 .5-1.9-3.1 1.5-1.7V9.6L3.4 7.9l1.9-3.1 2 .5Z' }]
	],
	folder: [
		['path', { d: 'M2.3 6a2 2 0 0 1 2-2h5l2.8 3h7.6a2 2 0 0 1 2 2v9.3a2 2 0 0 1-2 2H4.3a2 2 0 0 1-2-2Z' }]
	],
	shield: [
		['path', { d: 'm12 2 8.5 3.5V11Q20 18 12 22 4 18 3.5 11V5.5Z' }]
	],
	box: [
		['path', { d: 'm12 2 8.5 4.8v10.4L12 22l-8.5-4.8V6.8L12 2Z' }],
		['path', { d: 'M12 22V12m8.5-5.2L12 12 3.5 6.8' }]
	],
	stats: [
		['path', { d: 'M4 20v-7m8 7V4m8 16V9' }]
	],
	wifi: [
		['path', { d: 'M2 8a16 16 0 0 1 20 0M5.4 12a10.4 10.4 0 0 1 13.2 0M9 16a5 5 0 0 1 6 0' }],
		['circle', { cx: 12, cy: 19.5, r: '.8', fill: 'currentColor' }]
	],
	logout: [
		['path', { d: 'M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4m7 14 5-5-5-5m5 5H9' }]
	],
	plugin: [
		['rect', { x: 3.5, y: 3.5, width: 17, height: 17, rx: 3.5 }],
		['path', { d: 'M9 12h6m-3-3v6' }]
	],
	chevron: [
		['path', { d: 'm6 9 6 6 6-6' }]
	],
	search: [
		['circle', { cx: 10.5, cy: 10.5, r: 7.4 }],
		['path', { d: 'm16 16 5 5' }]
	],
	moon: [
		['path', { d: 'M21 13A9.3 9.3 0 0 1 11 3a9.3 9.3 0 1 0 10 10Z' }]
	],
	sun: [
		['circle', { cx: 12, cy: 12, r: 4 }],
		['path', { d: 'M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.4 1.4M19 19l-1.4-1.4M5 19l1.4-1.4M19 5l-1.4 1.4' }]
	],
	x: [
		['path', { d: 'M5 5l14 14M19 5 5 19' }]
	]
};

var CATEGORY_ICON_MAP = {
	'zwrt-home': 'grid',
	'ont': 'pon',
	'status': 'activity',
	'network': 'world',
	'services': 'layers',
	'store': 'store',
	'istore': 'store',
	'system': 'settings',
	'nas': 'folder',
	'storage': 'folder',
	'vpn': 'shield',
	'proxy': 'shield',
	'docker': 'box',
	'statistics': 'stats',
	'bandwidth': 'stats',
	'modem': 'wifi',
	'logout': 'logout'
};

function appendChildren(parent, children) {
	if (children == null)
		return;
	if (!Array.isArray(children))
		children = [ children ];
	for (var i = 0; i < children.length; i++) {
		var c = children[i];
		if (c == null || c === false)
			continue;
		if (typeof c === 'string' || typeof c === 'number')
			parent.appendChild(document.createTextNode(String(c)));
		else
			parent.appendChild(c);
	}
}

function el(tag, attrs, children) {
	var node = document.createElement(tag);
	if (attrs) {
		var keys = Object.keys(attrs);
		for (var i = 0; i < keys.length; i++) {
			var k = keys[i];
			var v = attrs[k];
			if (v == null || v === false)
				continue;
			if (k === 'class' || k === 'className')
				node.className = String(v);
			else if (k === 'text')
				node.textContent = String(v);
			else if (k.indexOf('on') === 0 && typeof v === 'function')
				node.addEventListener(k.slice(2).toLowerCase(), v);
			else
				node.setAttribute(k, v === true ? '' : String(v));
		}
	}
	appendChildren(node, children);
	return node;
}

function svgEl(tag, attrs) {
	var node = document.createElementNS(SVG_NS, tag);
	if (attrs) {
		var keys = Object.keys(attrs);
		for (var i = 0; i < keys.length; i++) {
			var k = keys[i];
			var v = attrs[k];
			if (v != null && v !== false)
				node.setAttribute(k, String(v));
		}
	}
	return node;
}

function makeIcon(name, extraClass) {
	var spec = MENU_ICONS[name] || MENU_ICONS.plugin;
	var cls = extraClass ? ('zwrt-ic ' + extraClass) : 'zwrt-ic';
	var svg = svgEl('svg', { 'class': cls, viewBox: '0 0 24 24', 'aria-hidden': 'true' });
	for (var i = 0; i < spec.length; i++)
		svg.appendChild(svgEl(spec[i][0], spec[i][1]));
	return svg;
}

function iconKeyForSlug(slug) {
	var key = String(slug || '').toLowerCase();
	if (CATEGORY_ICON_MAP[key])
		return CATEGORY_ICON_MAP[key];
	if (key.indexOf('docker') >= 0 || key.indexOf('container') >= 0)
		return 'box';
	if (key.indexOf('vpn') >= 0 || key.indexOf('firewall') >= 0 || key.indexOf('pass') >= 0 || key.indexOf('clash') >= 0)
		return 'shield';
	if (key.indexOf('nas') >= 0 || key.indexOf('disk') >= 0 || key.indexOf('file') >= 0 || key.indexOf('smb') >= 0 || key.indexOf('share') >= 0)
		return 'folder';
	if (key.indexOf('store') >= 0 || key.indexOf('app') >= 0)
		return 'store';
	if (key.indexOf('stat') >= 0 || key.indexOf('chart') >= 0 || key.indexOf('monitor') >= 0)
		return 'stats';
	if (key.indexOf('wifi') >= 0 || key.indexOf('wlan') >= 0 || key.indexOf('modem') >= 0)
		return 'wifi';
	return 'plugin';
}

function clearNode(node) {
	if (!node)
		return;
	while (node.firstChild)
		node.removeChild(node.firstChild);
}

function tr(str) {
	if (typeof _ === 'function')
		return _(str);
	return String(str || '');
}

function buildUrl() {
	if (typeof L !== 'undefined' && typeof L.url === 'function')
		return L.url.apply(L, arguments);
	var parts = [];
	for (var i = 0; i < arguments.length; i++) {
		if (arguments[i])
			parts.push(String(arguments[i]).replace(/^\/+|\/+$/g, ''));
	}
	return '/cgi-bin/luci/' + parts.join('/');
}

function getDispatchPath() {
	if (typeof L !== 'undefined' && L.env && Array.isArray(L.env.dispatchpath))
		return L.env.dispatchpath;
	return [];
}

function getRequestPath() {
	if (typeof L !== 'undefined' && L.env && Array.isArray(L.env.requestpath))
		return L.env.requestpath;
	return [];
}

function isDarkMode() {
	if (typeof document === 'undefined')
		return false;
	return !!(document.documentElement && document.documentElement.classList.contains('dark'));
}

function applyGlobalTheme(dark, persist) {
	var isDark = !!dark;
	if (typeof document !== 'undefined') {
		if (document.documentElement) {
			document.documentElement.classList.toggle('dark', isDark);
			document.documentElement.classList.toggle('light', !isDark);
			document.documentElement.setAttribute('data-darkmode', isDark ? 'true' : 'false');
		}
		if (document.body)
			document.body.setAttribute('theme', isDark ? 'dark' : 'light');
	}
	if (persist) {
		try {
			if (window.localStorage)
				window.localStorage.setItem(THEME_STORAGE_KEY, isDark ? 'dark' : 'light');
		} catch (e) {}
	}
	try {
		if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function' && typeof CustomEvent === 'function')
			window.dispatchEvent(new CustomEvent('zwrt-theme-change', { detail: { dark: isDark } }));
	} catch (e) {}
}

return baseclass.extend({
	__init__: function() {
		var self = this;
		this.searchEntries = [];
		this.searchSelected = 0;
		this.searchDialog = null;

		this.initThemeToggle();
		this.initMobileDrawer();

		ui.menu.load().then(function(tree) {
			self.render(tree);
		});
	},

	render: function(tree) {
		var dp = getDispatchPath();
		var activeMode = this.renderModeMenu(tree);

		if (activeMode) {
			this.renderSidebarMenu(activeMode, activeMode.name);
			this.renderBreadcrumb(activeMode, activeMode.name);
			this.collectSearchEntries(activeMode, activeMode.name);
		}

		if (dp.length >= 3) {
			var node = tree;
			var url = '';
			for (var i = 0; i < 3 && node; i++) {
				node = node.children ? node.children[dp[i]] : null;
				url = url + (url ? '/' : '') + dp[i];
			}
			if (node)
				this.renderTabMenu(node, url, 0);
		}

		this.initQuickSearch();
	},

	renderModeMenu: function(tree) {
		var ul = document.querySelector('#modemenu');
		var children = ui.menu.getChildren(tree);
		var rp = getRequestPath();
		var activeMode = null;

		if (ul)
			clearNode(ul);

		for (var i = 0; i < children.length; i++) {
			var child = children[i];
			var isActive = rp.length ? (child.name === rp[0]) : (i === 0);
			if (isActive)
				activeMode = child;
			if (ul) {
				ul.appendChild(el('li', { 'class': isActive ? 'active' : null }, [
					el('a', { href: buildUrl(child.name), text: tr(child.title) })
				]));
			}
		}

		if (ul && children.length > 1)
			ul.style.display = '';

		return activeMode || children[0] || null;
	},

	renderSidebarMenu: function(modeNode, modeUrl) {
		var nav = document.querySelector('#zwrtMainMenu');
		if (!nav)
			return;
		clearNode(nav);

		var self = this;
		var dp = getDispatchPath();
		var topSlug = dp.length >= 2 ? dp[1] : '';
		var subSlug = dp.length >= 3 ? dp[2] : '';
		var isHomeRoute = (!topSlug || topSlug === 'zwrt-home');
		var topItems = ui.menu.getChildren(modeNode);

		for (var i = 0; i < topItems.length; i++) {
			var item = topItems[i];
			if (!item || !item.name)
				continue;

			var subItems = ui.menu.getChildren(item);
			var iconKey = iconKeyForSlug(item.name);
			var itemTitle = tr(item.title || item.name);
			var isTopActive = (topSlug === item.name) || (isHomeRoute && item.name === 'zwrt-home');

			if (subItems.length === 0) {
				var leafHref = buildUrl(modeUrl, item.name);
				var leafCls = 'zwrt-nav-link' + (isTopActive ? ' is-active' : '');
				if (item.name === 'logout')
					leafCls += ' zwrt-nav-logout';
				var leaf = el('a', {
					'class': leafCls,
					href: leafHref,
					'data-menu-slug': item.name,
					'aria-current': isTopActive ? 'page' : null
				}, [
					makeIcon(iconKey),
					el('span', { 'class': 'zwrt-nav-label', text: itemTitle })
				]);
				nav.appendChild(leaf);
				continue;
			}

			var openByDefault = isTopActive || (isHomeRoute && item.name === 'ont');
			var subList = el('ul', { 'class': 'zwrt-nav-sub' });
			for (var j = 0; j < subItems.length; j++) {
				var sub = subItems[j];
				if (!sub || !sub.name)
					continue;
				var isSubActive = isTopActive && (subSlug === sub.name);
				var subLink = el('a', {
					'class': 'zwrt-nav-sublink' + (isSubActive ? ' is-active' : ''),
					href: buildUrl(modeUrl, item.name, sub.name),
					'data-menu-slug': item.name + '/' + sub.name,
					'aria-current': isSubActive ? 'page' : null
				}, [
					el('span', { 'class': 'zwrt-nav-dot', 'aria-hidden': 'true' }),
					el('span', { 'class': 'zwrt-nav-label', text: tr(sub.title || sub.name) })
				]);
				subList.appendChild(el('li', {}, [ subLink ]));
			}

			var trigger = el('button', {
				type: 'button',
				'class': 'zwrt-nav-trigger' + (isTopActive ? ' is-current' : ''),
				'aria-expanded': openByDefault ? 'true' : 'false',
				'data-group-trigger': item.name
			}, [
				makeIcon(iconKey),
				el('span', { 'class': 'zwrt-nav-label', text: itemTitle }),
				makeIcon('chevron', 'zwrt-nav-chevron')
			]);

			var groupEl = el('div', {
				'class': 'zwrt-nav-group' + (openByDefault ? ' is-open' : '') + (isTopActive ? ' is-active' : ''),
				'data-menu-group': item.name
			}, [
				trigger,
				el('div', { 'class': 'zwrt-nav-subwrap' }, [ subList ])
			]);

			(function(grp, btn) {
				btn.addEventListener('click', function() {
					var nowOpen = !grp.classList.contains('is-open');
					grp.classList.toggle('is-open', nowOpen);
					btn.setAttribute('aria-expanded', nowOpen ? 'true' : 'false');
				});
			})(groupEl, trigger);

			nav.appendChild(groupEl);
		}

		nav.addEventListener('click', function(ev) {
			if (ev.target && ev.target.closest && ev.target.closest('a'))
				self.setDrawerOpen(false);
		});
	},

	renderBreadcrumb: function(modeNode, modeUrl) {
		var box = document.querySelector('#zwrtBreadcrumb');
		if (!box)
			return;
		var dp = getDispatchPath();
		if (dp.length < 2)
			return;

		var crumbs = [];
		var cur = modeNode;
		var accUrl = modeUrl;
		for (var i = 1; i < dp.length && cur && cur.children; i++) {
			var seg = dp[i];
			var next = cur.children[seg];
			if (!next)
				break;
			accUrl = accUrl + '/' + seg;
			crumbs.push({
				title: tr(next.title || seg),
				href: buildUrl(accUrl)
			});
			cur = next;
		}

		if (!crumbs.length)
			return;

		clearNode(box);
		for (var c = 0; c < crumbs.length; c++) {
			if (c > 0)
				box.appendChild(el('span', { 'class': 'zwrt-crumb-sep', 'aria-hidden': 'true', text: '/' }));
			if (c === crumbs.length - 1) {
				box.appendChild(el('span', { 'class': 'zwrt-crumb-current', text: crumbs[c].title }));
			} else {
				box.appendChild(el('a', { 'class': 'zwrt-crumb-parent', href: crumbs[c].href, text: crumbs[c].title }));
			}
		}
	},

	renderTabMenu: function(tree, url, level) {
		var container = document.querySelector('#tabmenu');
		if (!container)
			return null;
		var dp = getDispatchPath();
		var children = ui.menu.getChildren(tree);
		if (!children.length)
			return null;

		var ul = el('ul', { 'class': 'tabs' });
		var activeNode = null;
		var lvl = level || 0;

		for (var i = 0; i < children.length; i++) {
			var child = children[i];
			var isActive = (dp[3 + lvl] === child.name);
			var cls = 'tabmenu-item-' + child.name + (isActive ? ' active' : '');
			ul.appendChild(el('li', { 'class': cls }, [
				el('a', { href: buildUrl(url, child.name), text: tr(child.title || child.name) })
			]));
			if (isActive)
				activeNode = child;
		}

		if (!ul.children.length)
			return null;

		container.appendChild(ul);
		container.style.display = '';

		if (activeNode)
			this.renderTabMenu(activeNode, url + '/' + activeNode.name, lvl + 1);

		return ul;
	},

	collectSearchEntries: function(modeNode, modeUrl) {
		var entries = [];
		var topItems = ui.menu.getChildren(modeNode);

		for (var i = 0; i < topItems.length; i++) {
			var item = topItems[i];
			if (!item || !item.name || item.name === 'logout')
				continue;
			var topTitle = tr(item.title || item.name);
			var iconKey = iconKeyForSlug(item.name);
			var subItems = ui.menu.getChildren(item);

			if (!subItems.length) {
				entries.push({
					title: topTitle,
					group: '',
					path: modeUrl + '/' + item.name,
					url: buildUrl(modeUrl, item.name),
					icon: iconKey,
					searchText: (topTitle + ' ' + item.name).toLowerCase()
				});
			} else {
				for (var j = 0; j < subItems.length; j++) {
					var sub = subItems[j];
					if (!sub || !sub.name)
						continue;
					var subTitle = tr(sub.title || sub.name);
					entries.push({
						title: subTitle,
						group: topTitle,
						path: modeUrl + '/' + item.name + '/' + sub.name,
						url: buildUrl(modeUrl, item.name, sub.name),
						icon: iconKey,
						searchText: (topTitle + ' ' + subTitle + ' ' + item.name + ' ' + sub.name).toLowerCase()
					});
				}
			}
		}

		this.searchEntries = entries;
		if (typeof window !== 'undefined')
			window.__zwrtMenuItems = entries;
	},

	initQuickSearch: function() {
		var self = this;
		var trigger = document.querySelector('#zwrtQuickSearch');

		function ensureSearchModal() {
			if (self.searchDialog)
				return self.searchDialog;

			var input = el('input', {
				type: 'search',
				id: 'zwrtSearchInput',
				'class': 'zwrt-cmd-input',
				placeholder: '搜索功能页面、设置项或插件…',
				'aria-label': '搜索功能页面或插件',
				autocomplete: 'off'
			});
			var list = el('div', { 'class': 'zwrt-cmd-list', id: 'zwrtSearchList' });
			var closeBtn = el('button', {
				type: 'button',
				'class': 'zwrt-icon-btn',
				'aria-label': '关闭搜索'
			}, [ makeIcon('x') ]);

			var card = el('div', { 'class': 'zwrt-cmd-card', role: 'dialog', 'aria-modal': 'true', 'aria-label': '快捷功能搜索' }, [
				el('div', { 'class': 'zwrt-cmd-head' }, [
					makeIcon('search'),
					input,
					closeBtn
				]),
				list
			]);

			var backdrop = el('div', { 'class': 'zwrt-cmd-backdrop', id: 'zwrtSearchModal', hidden: true }, [ card ]);
			document.body.appendChild(backdrop);

			function closeModal() {
				backdrop.hidden = true;
				backdrop.classList.remove('is-open');
			}

			function renderList() {
				var q = String(input.value || '').toLowerCase().replace(/[\s-]+/g, '');
				var matched = self.searchEntries.filter(function(item) {
					return item.searchText.replace(/[\s-]+/g, '').indexOf(q) >= 0;
				});
				self.searchSelected = 0;
				clearNode(list);

				if (!matched.length) {
					list.appendChild(el('div', { 'class': 'zwrt-cmd-empty', text: '没有找到匹配的功能或插件' }));
					return;
				}

				for (var i = 0; i < matched.length; i++) {
					(function(entry, idx) {
						var row = el('a', {
							'class': 'zwrt-cmd-row' + (idx === 0 ? ' is-selected' : ''),
							href: entry.url
						}, [
							makeIcon(entry.icon),
							el('span', { 'class': 'zwrt-cmd-title', text: entry.title }),
							entry.group ? el('small', { 'class': 'zwrt-cmd-group', text: entry.group }) : null
						]);
						list.appendChild(row);
					})(matched[i], i);
				}
			}

			input.addEventListener('input', renderList);
			closeBtn.addEventListener('click', closeModal);
			backdrop.addEventListener('click', function(ev) {
				if (ev.target === backdrop)
					closeModal();
			});

			input.addEventListener('keydown', function(ev) {
				if (ev.isComposing)
					return;
				var rows = list.querySelectorAll('.zwrt-cmd-row');
				if (!rows.length)
					return;
				if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
					ev.preventDefault();
					self.searchSelected = (self.searchSelected + (ev.key === 'ArrowDown' ? 1 : -1) + rows.length) % rows.length;
					for (var k = 0; k < rows.length; k++)
						rows[k].classList.toggle('is-selected', k === self.searchSelected);
					if (typeof rows[self.searchSelected].scrollIntoView === 'function')
						rows[self.searchSelected].scrollIntoView({ block: 'nearest' });
				} else if (ev.key === 'Enter') {
					ev.preventDefault();
					var target = rows[self.searchSelected];
					if (target && target.getAttribute('href'))
						window.location.href = target.getAttribute('href');
				}
			});

			self.searchDialog = {
				backdrop: backdrop,
				input: input,
				open: function() {
					input.value = '';
					renderList();
					backdrop.hidden = false;
					backdrop.classList.add('is-open');
					input.focus();
				},
				close: closeModal,
				isOpen: function() {
					return !backdrop.hidden && backdrop.classList.contains('is-open');
				}
			};
			return self.searchDialog;
		}

		function openSearch() {
			self.setDrawerOpen(false);
			if (typeof window !== 'undefined' && typeof window.__zwrtOpenFinder === 'function') {
				window.__zwrtOpenFinder();
				return;
			}
			ensureSearchModal().open();
		}

		if (trigger) {
			trigger.addEventListener('click', openSearch);
		}

		document.addEventListener('keydown', function(ev) {
			if ((ev.metaKey || ev.ctrlKey) && String(ev.key || '').toLowerCase() === 'k') {
				if (typeof window !== 'undefined' && typeof window.__zwrtOpenFinder === 'function')
					return;
				ev.preventDefault();
				var dlg = ensureSearchModal();
				if (dlg.isOpen())
					dlg.close();
				else
					dlg.open();
				return;
			}
			if (ev.key === 'Escape') {
				if (self.searchDialog && self.searchDialog.isOpen()) {
					ev.preventDefault();
					self.searchDialog.close();
				}
				self.setDrawerOpen(false);
			}
		});
	},

	initThemeToggle: function() {
		var btn = document.querySelector('#zwrtThemeToggle');
		if (!btn)
			return;

		function syncButton(dark) {
			var label = dark ? '切换浅色模式' : '切换深色模式';
			btn.title = label;
			btn.setAttribute('aria-label', label);
			clearNode(btn);
			btn.appendChild(makeIcon(dark ? 'sun' : 'moon'));
		}

		syncButton(isDarkMode());

		btn.addEventListener('click', function() {
			var next = !isDarkMode();
			applyGlobalTheme(next, true);
			syncButton(next);
		});

		if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
			window.addEventListener('zwrt-theme-change', function(ev) {
				var dark = (ev && ev.detail && typeof ev.detail.dark === 'boolean') ? ev.detail.dark : isDarkMode();
				syncButton(dark);
			});
		}
	},

	setDrawerOpen: function(open) {
		var on = !!open;
		if (document.body)
			document.body.classList.toggle('zwrt-drawer-open', on);
		var toggleBtn = document.querySelector('#zwrtMenuToggle');
		if (toggleBtn)
			toggleBtn.setAttribute('aria-expanded', on ? 'true' : 'false');
	},

	initMobileDrawer: function() {
		var self = this;
		var toggleBtn = document.querySelector('#zwrtMenuToggle');
		var closeBtn = document.querySelector('#zwrtNavClose');
		var veil = document.querySelector('#zwrtVeil');

		if (toggleBtn) {
			toggleBtn.addEventListener('click', function() {
				self.setDrawerOpen(!document.body.classList.contains('zwrt-drawer-open'));
			});
		}
		if (closeBtn) {
			closeBtn.addEventListener('click', function() {
				self.setDrawerOpen(false);
			});
		}
		if (veil) {
			veil.addEventListener('click', function() {
				self.setDrawerOpen(false);
			});
		}
		if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
			window.addEventListener('resize', function() {
				if (window.innerWidth > 1160)
					self.setDrawerOpen(false);
			});
		}
	}
});
