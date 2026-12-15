# SPDX-License-Identifier: GPL-2.0-only
include $(TOPDIR)/rules.mk

LUCI_TITLE:=ZWRT Theme (Clean White-Blue Unified Shell)
LUCI_DESCRIPTION:=Native LuCI 25.12 ucode theme for ZWRT featuring a unified clean white-blue shell, dynamic LuCI menu discovery, live version branding, light/dark mode, and seamless homepage integration
LUCI_DEPENDS:=+luci-base
LUCI_PKGARCH:=all

PKG_NAME:=luci-theme-zwrt
PKG_VERSION:=2.1.2
PKG_RELEASE:=1
PKG_LICENSE:=GPL-2.0-only

define Package/luci-theme-zwrt/postinst
[ -n "$${IPKG_INSTROOT}" ] || { \
	rm -f /tmp/luci-indexcache.*
	rm -rf /tmp/luci-modulecache/
	exit 0
}
endef

include $(TOPDIR)/feeds/luci/luci.mk

# call BuildPackage - OpenWrt buildroot signature
