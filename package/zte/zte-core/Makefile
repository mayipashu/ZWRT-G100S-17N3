# SPDX-License-Identifier: GPL-2.0-only
include $(TOPDIR)/rules.mk

PKG_NAME:=zte-core
PKG_VERSION:=2.0.0
PKG_RELEASE:=20
PKG_LICENSE:=GPL-2.0-only

PKG_FILE_DEPENDS := \
	$(TOPDIR)/package/zte/zte-rs

include $(INCLUDE_DIR)/package.mk

define Package/zte-core
  SECTION:=utils
  CATEGORY:=Utilities
  TITLE:=ZWRT-OS 2.0 / ZTE ZX279133 unified pure-Rust multi-call control binary
  DEPENDS:=@TARGET_zte_zx279133 +kmod-zte-npu +kmod-zte-fnoffload +libgcc
endef

define Package/zte-core/description
  Unified zero-dependency pure-Rust multi-call binary (/usr/sbin/zte-core,
  /sbin/zwrt-core) dynamically linked against OpenWrt musl libc across all 37
  applets: ZWRT-OS 2.0 PID 1 init supervisor, transactional config engine,
  hardware flight recorder, cgroup v2 app sandbox, safe sysupgrade, RTNETLINK
  netd, epoll DHCP/DNS, nftables HW-offload/Fullcone firewall, Wi-Fi 7 MLO/WOE
  controller, zero-cloud Mesh, FTTR Mini-OLT, unified epoll/SSE Cockpit daemon
  with embedded PWA & native MCP server, plus all 21 v1.5.0 ZX279133 NPU/SQM/
  PON/IPTV/SEC applets.
endef

define Build/Prepare
	rm -rf $(PKG_BUILD_DIR)/zte-rs
	mkdir -p $(PKG_BUILD_DIR)/zte-rs
	$(CP) $(TOPDIR)/package/zte/zte-rs/Cargo.toml $(PKG_BUILD_DIR)/zte-rs/
	$(CP) $(TOPDIR)/package/zte/zte-rs/Cargo.lock $(PKG_BUILD_DIR)/zte-rs/
	$(CP) $(TOPDIR)/package/zte/zte-rs/crates $(PKG_BUILD_DIR)/zte-rs/
endef

define Build/Configure
endef

define Build/Compile
	env \
		PATH="$(HOME)/.cargo/bin:$(PATH)" \
		STAGING_DIR="$(STAGING_DIR)" \
		CARGO_TARGET_DIR="$(PKG_BUILD_DIR)/target" \
		CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="$(TARGET_CC)" \
		RUSTFLAGS="-C target-feature=-crt-static -C link-arg=-Wl,--gc-sections -C link-arg=-Wl,--as-needed" \
		cargo build --release --offline --locked \
			--manifest-path $(PKG_BUILD_DIR)/zte-rs/Cargo.toml \
			--bin zte-core \
			--target aarch64-unknown-linux-musl
endef

ZWRT_20_APPLETS := \
	zwrt-init \
	zte-agentd \
	zwrt-netd \
	zwrt-dnsdhcp \
	zwrt-fw \
	zwrt-wifid \
	zte-mesh \
	zte-miniolt \
	zte-mcp \
	zwrt-cfg \
	zwrt-flight \
	zwrt-sandbox \
	zwrt-sysupgrade \
	zwrt-hal \
	zwrt-cockpit

define Package/zte-core/install
	$(INSTALL_DIR) $(1)/sbin $(1)/usr/sbin $(1)/usr/libexec
	$(INSTALL_BIN) $(PKG_BUILD_DIR)/target/aarch64-unknown-linux-musl/release/zte-core $(1)/usr/sbin/zte-core
	$(LN) /usr/sbin/zte-core $(1)/sbin/zwrt-core
	for app in $(ZWRT_20_APPLETS); do \
		$(LN) zwrt-core $(1)/sbin/$$app; \
	done
	$(LN) ../sbin/zte-core $(1)/usr/libexec/zx279133-wan-ports
	$(LN) zte-core $(1)/usr/sbin/cpupin
	$(LN) zte-core $(1)/usr/sbin/client-limits
endef

$(eval $(call BuildPackage,zte-core))
