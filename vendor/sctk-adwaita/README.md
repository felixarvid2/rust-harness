# sctk-adwaita, without the title bar

[sctk-adwaita](https://github.com/PolyMeilex/sctk-adwaita) draws a title bar for
windows on desktops that do not. winit makes one for every window that starts, also
when the window has said that it does not want it, and before the title bar can be
hidden it has asked the desktop about its colours, its buttons and its font. That is
four other programs that are run, one after the other, while the window waits.

Loriner's window has a title bar of its own, from libcosmic. So this crate has the
name and the parts of sctk-adwaita that winit uses, and hands all of it on to the
simple frame in smithay-client-toolkit, which costs nothing as long as it is hidden.

Without the line in `[patch.crates-io]` in the workspace's `Cargo.toml` all works as
before, only slower.
