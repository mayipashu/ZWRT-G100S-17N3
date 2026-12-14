# SPDX-License-Identifier: GPL-2.0-only
include $(TOPDIR)/rules.mk

PKG_NAME:=zte-core
PKG_VERSION:=2.0.0
PKG_RELEASE:=16
PKG_LICENSE:=GPL-2.0-only

PKG_FILE_DEPENDS := \
	$(TOPDIR)/package/zte/zte-rs

include $(INCLUDE_DIR)/package.mk

define Package/zte-core
  SECTION:=utils
  CATEGORY:=Utilities
  TITLE:=ZTE ZX279133/ZX279132 unified Rust multi-call control binary
  DEPENDS:=@TARGET_zte_zx279133 +kmod-zte-npu +kmod-zte-fnoffload +libgcc
endef

define Package/zte-core/description
  Unified zero-dependency Rust multi-call control binary (/usr/sbin/zte-core)
  dynamically linked against OpenWrt musl libc, driving /dev/zx279133-ctl,
  /dev/zte-pon, and /dev/zx279133-sec across all 21 ZTE applets: NPU QoS,
  WAN topology sync, CPU pinning, Smart SQM v5 / ZOAF v2 / MAC telemetry,
  load-aware autorate, zero-fork LuCI helpers, IPTV multicast/MSD/ctl,
  PON ONU OMCI/EPON/FTTR/SHM stack, calibration, fwslot, caldata, and BTTL SEC.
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

define Package/zte-core/install
	$(INSTALL_DIR) $(1)/usr/sbin $(1)/usr/libexec
	$(INSTALL_BIN) $(PKG_BUILD_DIR)/target/aarch64-unknown-linux-musl/release/zte-core $(1)/usr/sbin/zte-core
	$(LN) ../sbin/zte-core $(1)/usr/libexec/zx279133-wan-ports
	$(LN) zte-core $(1)/usr/sbin/cpupin
	$(LN) zte-core $(1)/usr/sbin/client-limits
endef

$(eval $(call BuildPackage,zte-core))
