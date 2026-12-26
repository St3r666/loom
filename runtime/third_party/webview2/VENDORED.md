# Vendored Microsoft Edge WebView2 SDK (offline ABI reference + x64 loader)

All files in this directory come from the official `Microsoft.Web.WebView2` NuGet package.
No files were copied from unrelated application installs under `Program Files` or
`%LOCALAPPDATA%` (Office, OneDrive, Google Drive, etc.).

## Package source

| Field | Value |
| :--- | :--- |
| Package ID | `Microsoft.Web.WebView2` |
| Pinned version | `1.0.4443.33` (stable) |
| Official package URL | `https://api.nuget.org/v3-flatcontainer/microsoft.web.webview2/1.0.4443.33/microsoft.web.webview2.1.0.4443.33.nupkg` |
| Version index | `https://api.nuget.org/v3-flatcontainer/microsoft.web.webview2/index.json` |
| Retrieved | 2026-12-26 |
| License | Microsoft WebView2 SDK license (BSD-3-Clause style), from `LICENSE.txt` inside the package: "Copyright (C) Microsoft Corporation. All rights reserved. Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met: ..." |

## Vendored files and SHA-256

| File | Package path | SHA-256 |
| :--- | :--- | :--- |
| `WebView2Loader.dll` | `build/native/x64/WebView2Loader.dll` | `dd047a017443d2464760e48a135908e95a87d4b2a08e12e2b60ce54d94596044` |
| `WebView2.h` | `build/native/include/WebView2.h` | `730fa7bf0c90f0f3caebff4a2fd3827afa894c67bbc8fe06ffff0037183c9198` |
| `WebView2.idl` | `WebView2.idl` | `0e17b6af1f814ae5adfe2b423f8064dc6e09426688a89ab294b441c669e74233` |

## Loader binary metadata

- File version / product version: `1.0.4443.33`
- Company: `Microsoft Corporation`
- Description: `Microsoft Edge Embedded Browser WebView Loader`
- Architecture: x64 (PE32+)
- Authenticode signature (`Get-AuthenticodeSignature`): `Valid`
- Signer subject: `CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US`
- Signer issuer: `CN=Microsoft Code Signing PCA 2024, O=Microsoft Corporation, C=US`

## Usage rules

- `WebView2.h` and `WebView2.idl` are **offline ABI audit references only**. They are
  C++/MIDL and must never be `#include`d from `runtime/*.c`. The strict-C11 build interface
  is the hand-written `runtime/loom_webview2_c_abi.h`, whose COM interface IIDs and vtable
  slot order were cross-checked slot-by-slot against these files (IUnknown + 58
  `ICoreWebView2` methods + `_2`.._22 additions = 125 slots; `ICoreWebView2Environment7`
  = 16 slots; `ICoreWebView2Controller` = 26 slots; `ICoreWebView2Settings` = 21 slots;
  `ICoreWebView2EnvironmentOptions` = 11 slots).
- At run time the native shell loads `WebView2Loader.dll` by absolute path beside the
  executable (`GetModuleFileNameW` + `LoadLibraryW`), never via `PATH`.
- The loader DLL is not imported at link time (`WebView2Loader.lib` is not used); exports
  are resolved with `GetProcAddress`.
