# SPDX-License-Identifier: GPL-2.0-only
include $(TOPDIR)/rules.mk

LUCI_TITLE:=LuCI Support for ZTE ZX279133 Native PON v4.0 (SHM & Precision UI)
LUCI_DEPENDS:=+luci-base +zte-pon-tools +zte-core
LUCI_PKGARCH:=all

PKG_NAME:=luci-app-zte-pon
PKG_VERSION:=4.0.0
PKG_RELEASE:=6
PKG_LICENSE:=GPL-2.0-only

define Build/Prepare/luci-app-zte-pon
	rm -f $(PKG_BUILD_DIR)/root/usr/sbin/zte-pon-mgr
	$(LN) zte-core $(PKG_BUILD_DIR)/root/usr/sbin/zte-pon-mgr
endef

include $(TOPDIR)/feeds/luci/luci.mk

# call BuildPackage - OpenWrt buildroot signature
