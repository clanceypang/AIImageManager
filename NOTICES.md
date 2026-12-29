# 第三方说明 · Third-party distribution notes

[Desktop notices](THIRD_PARTY.txt) include exact crate versions and upstream source archives for the Windows dependency tree, plus frontend notices. Inventory includes build-time macros that may not be part of the final executable. The MPL-2.0 components cssparser, cssparser-macros, dtoa-short, option-ext and selectors are unmodified. Their covered source files remain under the MPL and can be obtained through the corresponding links in the inventory. See [MPL §3.2](https://www.mozilla.org/en-US/MPL/2.0/).

- [Tauri](https://github.com/tauri-apps/tauri) and [NSIS utilities](https://github.com/tauri-apps/nsis-tauri-utils) retain their licenses. [NSIS licensing](https://nsis.sourceforge.io/License) covers the generated installer and plugins. [WebView2 SDK](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47/License) includes the loader. Microsoft distributes the [WebView2 Runtime](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution) separately.
- [Lucide](https://lucide.dev/license) includes Feather components. The application icon is separately drawn in app-icon.svg. No font files are distributed. The bundled [SQLite library](https://www.sqlite.org/copyright.html) is dedicated to the public domain.
- The optional runtime runs as a separate local process. See its [notices](sidecar/THIRD_PARTY.txt), [pinned dependencies](sidecar/requirements-build.txt), and [PyInstaller exception](https://pyinstaller.org/en/stable/license.html). The exception does not override dependency terms. NumPy 2.4.6 is included under its BSD terms. At package time its two unsigned extensions _multiarray_umath and _pocketfft_umath are adapted to use the standard system MSVCP140.dll import. The scikit-learn distributor initialization module loads system DLLs only. Microsoft Visual C++ runtime DLLs are excluded. Use the [system prerequisite](MODELS.md).
- The desktop MIT license grants no rights to external weights. Consult [model notes](MODELS.md) for the limits of each adapter.

Third-party copyright notices, author contacts and license texts belong to their respective upstream projects.

