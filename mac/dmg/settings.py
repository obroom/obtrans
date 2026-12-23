# dmg 打开后的窗口 (package.sh 交给 dmgbuild): 左边程序, 右边「应用程序」, 中间是 background.swift 画的箭头
app = defines["app"]
background = defines["background"]
files = [app]
symlinks = {"Applications": "/Applications"}
format = "UDZO"
window_rect = ((240, 200), (660, 430))
default_view = "icon-view"
show_status_bar = show_tab_view = show_toolbar = show_pathbar = show_sidebar = False
icon_size = 128
text_size = 14
icon_locations = {"ObTrans.app": (165, 205), "Applications": (495, 205)}
