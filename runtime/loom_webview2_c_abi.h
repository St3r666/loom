/*
 * loom_webview2_c_abi.h - Hand-written strict C11 ABI mirror of the subset of
 * the Microsoft Edge WebView2 COM API used by runtime/loom_webview_win32.c.
 *
 * Source of truth: vendored WebView2 SDK 1.0.4443.33
 *   runtime/third_party/webview2/WebView2.h
 *   runtime/third_party/webview2/WebView2.idl
 * Vtable member order, parameter types, and IIDs below were generated from the
 * vendored WebView2.h and audited slot-by-slot against WebView2.idl.
 *
 * This header is a self-contained offline ABI reference for the runtime. It is
 * NOT WebView2.h and must never be replaced by #include <WebView2.h>; the
 * C11 runtime deliberately avoids the C++-only SDK headers. Only plain C11
 * declarations (no C++ classes, no Windows SDK COM headers) appear here.
 *
 * Naming: every COM interface ICoreWebView2Xxx is mirrored as
 *   struct LoomWvICoreWebView2Xxx      { const ...Vtbl *lpVtbl; };
 *   struct LoomWvICoreWebView2XxxVtbl  { ... };
 * Derived interface vtables embed the base vtable as their first member
 * (named "base"), so member order is identical to a flattened COM vtable.
 * IUnknown slots (QueryInterface, AddRef, Release) take void *self in the
 * base interfaces and are inherited unchanged by derived interfaces.
 */
#ifndef LOOM_WEBVIEW2_C_ABI_H
#define LOOM_WEBVIEW2_C_ABI_H

#include <stddef.h>
#include <stdint.h>
#include <wchar.h>

#ifdef __cplusplus
extern "C" {
#endif

#define LOOM_WV_SDK_VERSION L"1.0.4443.33"

/* ----- Basic WebView2 / COM type aliases (C11, no SDK headers) ---------- */

typedef struct LoomWvGuid {
    uint32_t Data1;
    uint16_t Data2;
    uint16_t Data3;
    unsigned char Data4[8];
} LoomWvGuid;

typedef long LoomWvHresult;
typedef unsigned long LoomWvUlong;
typedef int LoomWvBool;
typedef unsigned int LoomWvUint32;
typedef unsigned long long LoomWvUint64;

typedef struct LoomWvRect {
    long left;
    long top;
    long right;
    long bottom;
} LoomWvRect;

typedef struct LoomWvPoint {
    long x;
    long y;
} LoomWvPoint;

typedef struct LoomWvColor {
    unsigned char a;
    unsigned char r;
    unsigned char g;
    unsigned char b;
} LoomWvColor;

typedef struct LoomWvEventToken {
    long long value;
} LoomWvEventToken;

#define LOOM_WV_S_OK ((LoomWvHresult)0)
#define LOOM_WV_S_FALSE ((LoomWvHresult)1)
#define LOOM_WV_E_NOINTERFACE ((LoomWvHresult)0x80004002L)
#define LOOM_WV_E_POINTER ((LoomWvHresult)0x80004003L)
#define LOOM_WV_E_FAIL ((LoomWvHresult)0x80004005L)
#define LOOM_WV_E_OUTOFMEMORY ((LoomWvHresult)0x8007000EL)
#define LOOM_WV_E_INVALIDARG ((LoomWvHresult)0x80070057L)
#define LOOM_WV_E_NOTIMPL ((LoomWvHresult)0x80004001L)

/* Enum values used by the runtime (from WebView2.h). */
#define LOOM_WV_WEB_RESOURCE_CONTEXT_ALL 0
#define LOOM_WV_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL 0xFFFFFFFFu

/* ----- Forward interface declarations ---------------------------------- */

typedef struct LoomWvICoreWebView2EnvironmentOptions LoomWvICoreWebView2EnvironmentOptions;
typedef struct LoomWvICoreWebView2EnvironmentOptionsVtbl LoomWvICoreWebView2EnvironmentOptionsVtbl;
typedef struct LoomWvICoreWebView2Environment LoomWvICoreWebView2Environment;
typedef struct LoomWvICoreWebView2EnvironmentVtbl LoomWvICoreWebView2EnvironmentVtbl;
typedef struct LoomWvICoreWebView2Environment2 LoomWvICoreWebView2Environment2;
typedef struct LoomWvICoreWebView2Environment2Vtbl LoomWvICoreWebView2Environment2Vtbl;
typedef struct LoomWvICoreWebView2Environment3 LoomWvICoreWebView2Environment3;
typedef struct LoomWvICoreWebView2Environment3Vtbl LoomWvICoreWebView2Environment3Vtbl;
typedef struct LoomWvICoreWebView2Environment4 LoomWvICoreWebView2Environment4;
typedef struct LoomWvICoreWebView2Environment4Vtbl LoomWvICoreWebView2Environment4Vtbl;
typedef struct LoomWvICoreWebView2Environment5 LoomWvICoreWebView2Environment5;
typedef struct LoomWvICoreWebView2Environment5Vtbl LoomWvICoreWebView2Environment5Vtbl;
typedef struct LoomWvICoreWebView2Environment6 LoomWvICoreWebView2Environment6;
typedef struct LoomWvICoreWebView2Environment6Vtbl LoomWvICoreWebView2Environment6Vtbl;
typedef struct LoomWvICoreWebView2Environment7 LoomWvICoreWebView2Environment7;
typedef struct LoomWvICoreWebView2Environment7Vtbl LoomWvICoreWebView2Environment7Vtbl;
typedef struct LoomWvICoreWebView2Controller LoomWvICoreWebView2Controller;
typedef struct LoomWvICoreWebView2ControllerVtbl LoomWvICoreWebView2ControllerVtbl;
typedef struct LoomWvICoreWebView2Settings LoomWvICoreWebView2Settings;
typedef struct LoomWvICoreWebView2SettingsVtbl LoomWvICoreWebView2SettingsVtbl;
typedef struct LoomWvICoreWebView2 LoomWvICoreWebView2;
typedef struct LoomWvICoreWebView2Vtbl LoomWvICoreWebView2Vtbl;
typedef struct LoomWvICoreWebView2_2 LoomWvICoreWebView2_2;
typedef struct LoomWvICoreWebView2_2Vtbl LoomWvICoreWebView2_2Vtbl;
typedef struct LoomWvICoreWebView2_3 LoomWvICoreWebView2_3;
typedef struct LoomWvICoreWebView2_3Vtbl LoomWvICoreWebView2_3Vtbl;
typedef struct LoomWvICoreWebView2_4 LoomWvICoreWebView2_4;
typedef struct LoomWvICoreWebView2_4Vtbl LoomWvICoreWebView2_4Vtbl;
typedef struct LoomWvICoreWebView2_5 LoomWvICoreWebView2_5;
typedef struct LoomWvICoreWebView2_5Vtbl LoomWvICoreWebView2_5Vtbl;
typedef struct LoomWvICoreWebView2_6 LoomWvICoreWebView2_6;
typedef struct LoomWvICoreWebView2_6Vtbl LoomWvICoreWebView2_6Vtbl;
typedef struct LoomWvICoreWebView2_7 LoomWvICoreWebView2_7;
typedef struct LoomWvICoreWebView2_7Vtbl LoomWvICoreWebView2_7Vtbl;
typedef struct LoomWvICoreWebView2_8 LoomWvICoreWebView2_8;
typedef struct LoomWvICoreWebView2_8Vtbl LoomWvICoreWebView2_8Vtbl;
typedef struct LoomWvICoreWebView2_9 LoomWvICoreWebView2_9;
typedef struct LoomWvICoreWebView2_9Vtbl LoomWvICoreWebView2_9Vtbl;
typedef struct LoomWvICoreWebView2_10 LoomWvICoreWebView2_10;
typedef struct LoomWvICoreWebView2_10Vtbl LoomWvICoreWebView2_10Vtbl;
typedef struct LoomWvICoreWebView2_11 LoomWvICoreWebView2_11;
typedef struct LoomWvICoreWebView2_11Vtbl LoomWvICoreWebView2_11Vtbl;
typedef struct LoomWvICoreWebView2_12 LoomWvICoreWebView2_12;
typedef struct LoomWvICoreWebView2_12Vtbl LoomWvICoreWebView2_12Vtbl;
typedef struct LoomWvICoreWebView2_13 LoomWvICoreWebView2_13;
typedef struct LoomWvICoreWebView2_13Vtbl LoomWvICoreWebView2_13Vtbl;
typedef struct LoomWvICoreWebView2_14 LoomWvICoreWebView2_14;
typedef struct LoomWvICoreWebView2_14Vtbl LoomWvICoreWebView2_14Vtbl;
typedef struct LoomWvICoreWebView2_15 LoomWvICoreWebView2_15;
typedef struct LoomWvICoreWebView2_15Vtbl LoomWvICoreWebView2_15Vtbl;
typedef struct LoomWvICoreWebView2_16 LoomWvICoreWebView2_16;
typedef struct LoomWvICoreWebView2_16Vtbl LoomWvICoreWebView2_16Vtbl;
typedef struct LoomWvICoreWebView2_17 LoomWvICoreWebView2_17;
typedef struct LoomWvICoreWebView2_17Vtbl LoomWvICoreWebView2_17Vtbl;
typedef struct LoomWvICoreWebView2_18 LoomWvICoreWebView2_18;
typedef struct LoomWvICoreWebView2_18Vtbl LoomWvICoreWebView2_18Vtbl;
typedef struct LoomWvICoreWebView2_19 LoomWvICoreWebView2_19;
typedef struct LoomWvICoreWebView2_19Vtbl LoomWvICoreWebView2_19Vtbl;
typedef struct LoomWvICoreWebView2_20 LoomWvICoreWebView2_20;
typedef struct LoomWvICoreWebView2_20Vtbl LoomWvICoreWebView2_20Vtbl;
typedef struct LoomWvICoreWebView2_21 LoomWvICoreWebView2_21;
typedef struct LoomWvICoreWebView2_21Vtbl LoomWvICoreWebView2_21Vtbl;
typedef struct LoomWvICoreWebView2_22 LoomWvICoreWebView2_22;
typedef struct LoomWvICoreWebView2_22Vtbl LoomWvICoreWebView2_22Vtbl;
typedef struct LoomWvICoreWebView2WebResourceRequestedEventArgs LoomWvICoreWebView2WebResourceRequestedEventArgs;
typedef struct LoomWvICoreWebView2WebResourceRequestedEventArgsVtbl LoomWvICoreWebView2WebResourceRequestedEventArgsVtbl;
typedef struct LoomWvICoreWebView2WebResourceRequest LoomWvICoreWebView2WebResourceRequest;
typedef struct LoomWvICoreWebView2WebResourceRequestVtbl LoomWvICoreWebView2WebResourceRequestVtbl;
typedef struct LoomWvICoreWebView2WebResourceResponse LoomWvICoreWebView2WebResourceResponse;
typedef struct LoomWvICoreWebView2WebResourceResponseVtbl LoomWvICoreWebView2WebResourceResponseVtbl;
typedef struct LoomWvICoreWebView2HttpResponseHeaders LoomWvICoreWebView2HttpResponseHeaders;
typedef struct LoomWvICoreWebView2HttpResponseHeadersVtbl LoomWvICoreWebView2HttpResponseHeadersVtbl;
typedef struct LoomWvICoreWebView2NavigationStartingEventArgs LoomWvICoreWebView2NavigationStartingEventArgs;
typedef struct LoomWvICoreWebView2NavigationStartingEventArgsVtbl LoomWvICoreWebView2NavigationStartingEventArgsVtbl;
typedef struct LoomWvICoreWebView2NewWindowRequestedEventArgs LoomWvICoreWebView2NewWindowRequestedEventArgs;
typedef struct LoomWvICoreWebView2NewWindowRequestedEventArgsVtbl LoomWvICoreWebView2NewWindowRequestedEventArgsVtbl;
typedef struct LoomWvICoreWebView2WebMessageReceivedEventArgs LoomWvICoreWebView2WebMessageReceivedEventArgs;
typedef struct LoomWvICoreWebView2WebMessageReceivedEventArgsVtbl LoomWvICoreWebView2WebMessageReceivedEventArgsVtbl;
typedef struct LoomWvICoreWebView2NavigationCompletedEventArgs LoomWvICoreWebView2NavigationCompletedEventArgs;
typedef struct LoomWvICoreWebView2NavigationCompletedEventArgsVtbl LoomWvICoreWebView2NavigationCompletedEventArgsVtbl;
typedef struct LoomWvICoreWebView2WebResourceRequestedEventHandler LoomWvICoreWebView2WebResourceRequestedEventHandler;
typedef struct LoomWvICoreWebView2WebResourceRequestedEventHandlerVtbl LoomWvICoreWebView2WebResourceRequestedEventHandlerVtbl;
typedef struct LoomWvICoreWebView2NavigationStartingEventHandler LoomWvICoreWebView2NavigationStartingEventHandler;
typedef struct LoomWvICoreWebView2NavigationStartingEventHandlerVtbl LoomWvICoreWebView2NavigationStartingEventHandlerVtbl;
typedef struct LoomWvICoreWebView2NewWindowRequestedEventHandler LoomWvICoreWebView2NewWindowRequestedEventHandler;
typedef struct LoomWvICoreWebView2NewWindowRequestedEventHandlerVtbl LoomWvICoreWebView2NewWindowRequestedEventHandlerVtbl;
typedef struct LoomWvICoreWebView2WebMessageReceivedEventHandler LoomWvICoreWebView2WebMessageReceivedEventHandler;
typedef struct LoomWvICoreWebView2WebMessageReceivedEventHandlerVtbl LoomWvICoreWebView2WebMessageReceivedEventHandlerVtbl;
typedef struct LoomWvICoreWebView2NavigationCompletedEventHandler LoomWvICoreWebView2NavigationCompletedEventHandler;
typedef struct LoomWvICoreWebView2NavigationCompletedEventHandlerVtbl LoomWvICoreWebView2NavigationCompletedEventHandlerVtbl;
typedef struct LoomWvICoreWebView2DocumentTitleChangedEventHandler LoomWvICoreWebView2DocumentTitleChangedEventHandler;
typedef struct LoomWvICoreWebView2DocumentTitleChangedEventHandlerVtbl LoomWvICoreWebView2DocumentTitleChangedEventHandlerVtbl;
typedef struct LoomWvICoreWebView2WindowCloseRequestedEventHandler LoomWvICoreWebView2WindowCloseRequestedEventHandler;
typedef struct LoomWvICoreWebView2WindowCloseRequestedEventHandlerVtbl LoomWvICoreWebView2WindowCloseRequestedEventHandlerVtbl;
typedef struct LoomWvICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler LoomWvICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler;
typedef struct LoomWvICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandlerVtbl LoomWvICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandlerVtbl;
typedef struct LoomWvICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler LoomWvICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler;
typedef struct LoomWvICoreWebView2CreateCoreWebView2EnvironmentCompletedHandlerVtbl LoomWvICoreWebView2CreateCoreWebView2EnvironmentCompletedHandlerVtbl;
typedef struct LoomWvICoreWebView2CreateCoreWebView2ControllerCompletedHandler LoomWvICoreWebView2CreateCoreWebView2ControllerCompletedHandler;
typedef struct LoomWvICoreWebView2CreateCoreWebView2ControllerCompletedHandlerVtbl LoomWvICoreWebView2CreateCoreWebView2ControllerCompletedHandlerVtbl;

/* Forward declarations for interfaces referenced only as opaque pointers. */
typedef struct LoomWvICoreWebView2AcceleratorKeyPressedEventHandler LoomWvICoreWebView2AcceleratorKeyPressedEventHandler;
typedef struct LoomWvICoreWebView2BasicAuthenticationRequestedEventHandler LoomWvICoreWebView2BasicAuthenticationRequestedEventHandler;
typedef struct LoomWvICoreWebView2BrowserProcessExitedEventHandler LoomWvICoreWebView2BrowserProcessExitedEventHandler;
typedef struct LoomWvICoreWebView2CallDevToolsProtocolMethodCompletedHandler LoomWvICoreWebView2CallDevToolsProtocolMethodCompletedHandler;
typedef struct LoomWvICoreWebView2CapturePreviewCompletedHandler LoomWvICoreWebView2CapturePreviewCompletedHandler;
typedef struct LoomWvICoreWebView2ClearServerCertificateErrorActionsCompletedHandler LoomWvICoreWebView2ClearServerCertificateErrorActionsCompletedHandler;
typedef struct LoomWvICoreWebView2ClientCertificateRequestedEventHandler LoomWvICoreWebView2ClientCertificateRequestedEventHandler;
typedef struct LoomWvICoreWebView2ContainsFullScreenElementChangedEventHandler LoomWvICoreWebView2ContainsFullScreenElementChangedEventHandler;
typedef struct LoomWvICoreWebView2ContentLoadingEventHandler LoomWvICoreWebView2ContentLoadingEventHandler;
typedef struct LoomWvICoreWebView2ContextMenuRequestedEventHandler LoomWvICoreWebView2ContextMenuRequestedEventHandler;
typedef struct LoomWvICoreWebView2CookieManager LoomWvICoreWebView2CookieManager;
typedef struct LoomWvICoreWebView2CreateCoreWebView2CompositionControllerCompletedHandler LoomWvICoreWebView2CreateCoreWebView2CompositionControllerCompletedHandler;
typedef struct LoomWvICoreWebView2DOMContentLoadedEventHandler LoomWvICoreWebView2DOMContentLoadedEventHandler;
typedef struct LoomWvICoreWebView2Deferral LoomWvICoreWebView2Deferral;
typedef struct LoomWvICoreWebView2DevToolsProtocolEventReceiver LoomWvICoreWebView2DevToolsProtocolEventReceiver;
typedef struct LoomWvICoreWebView2DownloadStartingEventHandler LoomWvICoreWebView2DownloadStartingEventHandler;
typedef struct LoomWvICoreWebView2ExecuteScriptCompletedHandler LoomWvICoreWebView2ExecuteScriptCompletedHandler;
typedef struct LoomWvICoreWebView2ExecuteScriptWithResultCompletedHandler LoomWvICoreWebView2ExecuteScriptWithResultCompletedHandler;
typedef struct LoomWvICoreWebView2FaviconChangedEventHandler LoomWvICoreWebView2FaviconChangedEventHandler;
typedef struct LoomWvICoreWebView2FocusChangedEventHandler LoomWvICoreWebView2FocusChangedEventHandler;
typedef struct LoomWvICoreWebView2FrameCreatedEventHandler LoomWvICoreWebView2FrameCreatedEventHandler;
typedef struct LoomWvICoreWebView2GetFaviconCompletedHandler LoomWvICoreWebView2GetFaviconCompletedHandler;
typedef struct LoomWvICoreWebView2HistoryChangedEventHandler LoomWvICoreWebView2HistoryChangedEventHandler;
typedef struct LoomWvICoreWebView2HttpHeadersCollectionIterator LoomWvICoreWebView2HttpHeadersCollectionIterator;
typedef struct LoomWvICoreWebView2HttpRequestHeaders LoomWvICoreWebView2HttpRequestHeaders;
typedef struct LoomWvICoreWebView2IsDefaultDownloadDialogOpenChangedEventHandler LoomWvICoreWebView2IsDefaultDownloadDialogOpenChangedEventHandler;
typedef struct LoomWvICoreWebView2IsDocumentPlayingAudioChangedEventHandler LoomWvICoreWebView2IsDocumentPlayingAudioChangedEventHandler;
typedef struct LoomWvICoreWebView2IsMutedChangedEventHandler LoomWvICoreWebView2IsMutedChangedEventHandler;
typedef struct LoomWvICoreWebView2LaunchingExternalUriSchemeEventHandler LoomWvICoreWebView2LaunchingExternalUriSchemeEventHandler;
typedef struct LoomWvICoreWebView2MoveFocusRequestedEventHandler LoomWvICoreWebView2MoveFocusRequestedEventHandler;
typedef struct LoomWvICoreWebView2NewBrowserVersionAvailableEventHandler LoomWvICoreWebView2NewBrowserVersionAvailableEventHandler;
typedef struct LoomWvICoreWebView2PermissionRequestedEventHandler LoomWvICoreWebView2PermissionRequestedEventHandler;
typedef struct LoomWvICoreWebView2PointerInfo LoomWvICoreWebView2PointerInfo;
typedef struct LoomWvICoreWebView2PrintCompletedHandler LoomWvICoreWebView2PrintCompletedHandler;
typedef struct LoomWvICoreWebView2PrintSettings LoomWvICoreWebView2PrintSettings;
typedef struct LoomWvICoreWebView2PrintToPdfCompletedHandler LoomWvICoreWebView2PrintToPdfCompletedHandler;
typedef struct LoomWvICoreWebView2PrintToPdfStreamCompletedHandler LoomWvICoreWebView2PrintToPdfStreamCompletedHandler;
typedef struct LoomWvICoreWebView2ProcessFailedEventHandler LoomWvICoreWebView2ProcessFailedEventHandler;
typedef struct LoomWvICoreWebView2Profile LoomWvICoreWebView2Profile;
typedef struct LoomWvICoreWebView2ScriptDialogOpeningEventHandler LoomWvICoreWebView2ScriptDialogOpeningEventHandler;
typedef struct LoomWvICoreWebView2ServerCertificateErrorDetectedEventHandler LoomWvICoreWebView2ServerCertificateErrorDetectedEventHandler;
typedef struct LoomWvICoreWebView2SharedBuffer LoomWvICoreWebView2SharedBuffer;
typedef struct LoomWvICoreWebView2SourceChangedEventHandler LoomWvICoreWebView2SourceChangedEventHandler;
typedef struct LoomWvICoreWebView2StatusBarTextChangedEventHandler LoomWvICoreWebView2StatusBarTextChangedEventHandler;
typedef struct LoomWvICoreWebView2TrySuspendCompletedHandler LoomWvICoreWebView2TrySuspendCompletedHandler;
typedef struct LoomWvICoreWebView2WebResourceResponseReceivedEventHandler LoomWvICoreWebView2WebResourceResponseReceivedEventHandler;
typedef struct LoomWvICoreWebView2WindowFeatures LoomWvICoreWebView2WindowFeatures;
typedef struct LoomWvICoreWebView2ZoomFactorChangedEventHandler LoomWvICoreWebView2ZoomFactorChangedEventHandler;

/* ----- IUnknown --------------------------------------------------------- */

typedef struct LoomWvIUnknown LoomWvIUnknown;
typedef struct LoomWvIUnknownVtbl LoomWvIUnknownVtbl;
typedef struct LoomWvIStream LoomWvIStream;

struct LoomWvIUnknown {
    const LoomWvIUnknownVtbl *lpVtbl;
};
struct LoomWvIUnknownVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
};

/* ----- WebView2Loader.dll exports --------------------------------------- */

typedef LoomWvHresult (__stdcall *LoomWvGetAvailableBrowserVersionStringFn)(
    const wchar_t *browserExecutableFolder, wchar_t **versionInfo);
typedef LoomWvHresult (__stdcall *LoomWvCreateEnvWithOptionsFn)(
    const wchar_t *browserExecutableFolder,
    const wchar_t *userDataFolder,
    LoomWvICoreWebView2EnvironmentOptions *environmentOptions,
    LoomWvICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler *environmentCreatedHandler);

/* ----- Interface IID constants (as brace initializers) ------------------ */

/* Each macro expands to a LoomWvGuid brace initializer: { Data1, Data2, Data3, { 8 bytes } }. */
#define LOOM_WV_IID_ICoreWebView2EnvironmentOptions { 0x2fde08a8, 0x1e9a, 0x4766, { 0x8c, 0x05, 0x95, 0xa9, 0xce, 0xb9, 0xd1, 0xc5 } }
#define LOOM_WV_IID_ICoreWebView2Environment { 0xb96d755e, 0x0319, 0x4e92, { 0xa2, 0x96, 0x23, 0x43, 0x6f, 0x46, 0xa1, 0xfc } }
#define LOOM_WV_IID_ICoreWebView2Environment2 { 0x41f3632b, 0x5ef4, 0x404f, { 0xad, 0x82, 0x2d, 0x60, 0x6c, 0x5a, 0x9a, 0x21 } }
#define LOOM_WV_IID_ICoreWebView2Environment3 { 0x80a22ae3, 0xbe7c, 0x4ce2, { 0xaf, 0xe1, 0x5a, 0x50, 0x05, 0x6c, 0xde, 0xeb } }
#define LOOM_WV_IID_ICoreWebView2Environment4 { 0x20944379, 0x6dcf, 0x41d6, { 0xa0, 0xa0, 0xab, 0xc0, 0xfc, 0x50, 0xde, 0x0d } }
#define LOOM_WV_IID_ICoreWebView2Environment5 { 0x319e423d, 0xe0d7, 0x4b8d, { 0x92, 0x54, 0xae, 0x94, 0x75, 0xde, 0x9b, 0x17 } }
#define LOOM_WV_IID_ICoreWebView2Environment6 { 0xe59ee362, 0xacbd, 0x4857, { 0x9a, 0x8e, 0xd3, 0x64, 0x4d, 0x94, 0x59, 0xa9 } }
#define LOOM_WV_IID_ICoreWebView2Environment7 { 0x43c22296, 0x3bbd, 0x43a4, { 0x9c, 0x00, 0x5c, 0x0d, 0xf6, 0xdd, 0x29, 0xa2 } }
#define LOOM_WV_IID_ICoreWebView2Controller { 0x4d00c0d1, 0x9434, 0x4eb6, { 0x80, 0x78, 0x86, 0x97, 0xa5, 0x60, 0x33, 0x4f } }
#define LOOM_WV_IID_ICoreWebView2Settings { 0xe562e4f0, 0xd7fa, 0x43ac, { 0x8d, 0x71, 0xc0, 0x51, 0x50, 0x49, 0x9f, 0x00 } }
#define LOOM_WV_IID_ICoreWebView2 { 0x76eceacb, 0x0462, 0x4d94, { 0xac, 0x83, 0x42, 0x3a, 0x67, 0x93, 0x77, 0x5e } }
#define LOOM_WV_IID_ICoreWebView2_2 { 0x9e8f0cf8, 0xe670, 0x4b5e, { 0xb2, 0xbc, 0x73, 0xe0, 0x61, 0xe3, 0x18, 0x4c } }
#define LOOM_WV_IID_ICoreWebView2_3 { 0xa0d6df20, 0x3b92, 0x416d, { 0xaa, 0x0c, 0x43, 0x7a, 0x9c, 0x72, 0x78, 0x57 } }
#define LOOM_WV_IID_ICoreWebView2_4 { 0x20d02d59, 0x6df2, 0x42dc, { 0xbd, 0x06, 0xf9, 0x8a, 0x69, 0x4b, 0x13, 0x02 } }
#define LOOM_WV_IID_ICoreWebView2_5 { 0xbedb11b8, 0xd63c, 0x11eb, { 0xb8, 0xbc, 0x02, 0x42, 0xac, 0x13, 0x00, 0x03 } }
#define LOOM_WV_IID_ICoreWebView2_6 { 0x499aadac, 0xd92c, 0x4589, { 0x8a, 0x75, 0x11, 0x1b, 0xfc, 0x16, 0x77, 0x95 } }
#define LOOM_WV_IID_ICoreWebView2_7 { 0x79c24d83, 0x09a3, 0x45ae, { 0x94, 0x18, 0x48, 0x7f, 0x32, 0xa5, 0x87, 0x40 } }
#define LOOM_WV_IID_ICoreWebView2_8 { 0xe9632730, 0x6e1e, 0x43ab, { 0xb7, 0xb8, 0x7b, 0x2c, 0x9e, 0x62, 0xe0, 0x94 } }
#define LOOM_WV_IID_ICoreWebView2_9 { 0x4d7b2eab, 0x9fdc, 0x468d, { 0xb9, 0x98, 0xa9, 0x26, 0x0b, 0x5e, 0xd6, 0x51 } }
#define LOOM_WV_IID_ICoreWebView2_10 { 0xb1690564, 0x6f5a, 0x4983, { 0x8e, 0x48, 0x31, 0xd1, 0x14, 0x3f, 0xec, 0xdb } }
#define LOOM_WV_IID_ICoreWebView2_11 { 0x0be78e56, 0xc193, 0x4051, { 0xb9, 0x43, 0x23, 0xb4, 0x60, 0xc0, 0x8b, 0xdb } }
#define LOOM_WV_IID_ICoreWebView2_12 { 0x35d69927, 0xbcfa, 0x4566, { 0x93, 0x49, 0x6b, 0x3e, 0x0d, 0x15, 0x4c, 0xac } }
#define LOOM_WV_IID_ICoreWebView2_13 { 0xf75f09a8, 0x667e, 0x4983, { 0x88, 0xd6, 0xc8, 0x77, 0x3f, 0x31, 0x5e, 0x84 } }
#define LOOM_WV_IID_ICoreWebView2_14 { 0x6daa4f10, 0x4a90, 0x4753, { 0x88, 0x98, 0x77, 0xc5, 0xdf, 0x53, 0x41, 0x65 } }
#define LOOM_WV_IID_ICoreWebView2_15 { 0x517b2d1d, 0x7dae, 0x4a66, { 0xa4, 0xf4, 0x10, 0x35, 0x2f, 0xfb, 0x95, 0x18 } }
#define LOOM_WV_IID_ICoreWebView2_16 { 0x0eb34dc9, 0x9f91, 0x41e1, { 0x86, 0x39, 0x95, 0xcd, 0x59, 0x43, 0x90, 0x6b } }
#define LOOM_WV_IID_ICoreWebView2_17 { 0x702e75d4, 0xfd44, 0x434d, { 0x9d, 0x70, 0x1a, 0x68, 0xa6, 0xb1, 0x19, 0x2a } }
#define LOOM_WV_IID_ICoreWebView2_18 { 0x7a626017, 0x28be, 0x49b2, { 0xb8, 0x65, 0x3b, 0xa2, 0xb3, 0x52, 0x2d, 0x90 } }
#define LOOM_WV_IID_ICoreWebView2_19 { 0x6921f954, 0x79b0, 0x437f, { 0xa9, 0x97, 0xc8, 0x58, 0x11, 0x89, 0x7c, 0x68 } }
#define LOOM_WV_IID_ICoreWebView2_20 { 0xb4bc1926, 0x7305, 0x11ee, { 0xb9, 0x62, 0x02, 0x42, 0xac, 0x12, 0x00, 0x02 } }
#define LOOM_WV_IID_ICoreWebView2_21 { 0xc4980dea, 0x587b, 0x43b9, { 0x81, 0x43, 0x3e, 0xf3, 0xbf, 0x55, 0x2d, 0x95 } }
#define LOOM_WV_IID_ICoreWebView2_22 { 0xdb75dfc7, 0xa857, 0x4632, { 0xa3, 0x98, 0x69, 0x69, 0xdd, 0xe2, 0x6c, 0x0a } }
#define LOOM_WV_IID_ICoreWebView2WebResourceRequestedEventArgs { 0x453e667f, 0x12c7, 0x49d4, { 0xbe, 0x6d, 0xdd, 0xbe, 0x79, 0x56, 0xf5, 0x7a } }
#define LOOM_WV_IID_ICoreWebView2WebResourceRequest { 0x97055cd4, 0x512c, 0x4264, { 0x8b, 0x5f, 0xe3, 0xf4, 0x46, 0xce, 0xa6, 0xa5 } }
#define LOOM_WV_IID_ICoreWebView2WebResourceResponse { 0xaafcc94f, 0xfa27, 0x48fd, { 0x97, 0xdf, 0x83, 0x0e, 0xf7, 0x5a, 0xae, 0xc9 } }
#define LOOM_WV_IID_ICoreWebView2HttpResponseHeaders { 0x03c5ff5a, 0x9b45, 0x4a88, { 0x88, 0x1c, 0x89, 0xa9, 0xf3, 0x28, 0x61, 0x9c } }
#define LOOM_WV_IID_ICoreWebView2NavigationStartingEventArgs { 0x5b495469, 0xe119, 0x438a, { 0x9b, 0x18, 0x76, 0x04, 0xf2, 0x5f, 0x2e, 0x49 } }
#define LOOM_WV_IID_ICoreWebView2NewWindowRequestedEventArgs { 0x34acb11c, 0xfc37, 0x4418, { 0x91, 0x32, 0xf9, 0xc2, 0x1d, 0x1e, 0xaf, 0xb9 } }
#define LOOM_WV_IID_ICoreWebView2WebMessageReceivedEventArgs { 0x0f99a40c, 0xe962, 0x4207, { 0x9e, 0x92, 0xe3, 0xd5, 0x42, 0xef, 0xf8, 0x49 } }
#define LOOM_WV_IID_ICoreWebView2NavigationCompletedEventArgs { 0x30d68b7d, 0x20d9, 0x4752, { 0xa9, 0xca, 0xec, 0x84, 0x48, 0xfb, 0xb5, 0xc1 } }
#define LOOM_WV_IID_ICoreWebView2WebResourceRequestedEventHandler { 0xab00b74c, 0x15f1, 0x4646, { 0x80, 0xe8, 0xe7, 0x63, 0x41, 0xd2, 0x5d, 0x71 } }
#define LOOM_WV_IID_ICoreWebView2NavigationStartingEventHandler { 0x9adbe429, 0xf36d, 0x432b, { 0x9d, 0xdc, 0xf8, 0x88, 0x1f, 0xbd, 0x76, 0xe3 } }
#define LOOM_WV_IID_ICoreWebView2NewWindowRequestedEventHandler { 0xd4c185fe, 0xc81c, 0x4989, { 0x97, 0xaf, 0x2d, 0x3f, 0xa7, 0xab, 0x56, 0x51 } }
#define LOOM_WV_IID_ICoreWebView2WebMessageReceivedEventHandler { 0x57213f19, 0x00e6, 0x49fa, { 0x8e, 0x07, 0x89, 0x8e, 0xa0, 0x1e, 0xcb, 0xd2 } }
#define LOOM_WV_IID_ICoreWebView2NavigationCompletedEventHandler { 0xd33a35bf, 0x1c49, 0x4f98, { 0x93, 0xab, 0x00, 0x6e, 0x05, 0x33, 0xfe, 0x1c } }
#define LOOM_WV_IID_ICoreWebView2DocumentTitleChangedEventHandler { 0xf5f2b923, 0x953e, 0x4042, { 0x9f, 0x95, 0xf3, 0xa1, 0x18, 0xe1, 0xaf, 0xd4 } }
#define LOOM_WV_IID_ICoreWebView2WindowCloseRequestedEventHandler { 0x5c19e9e0, 0x092f, 0x486b, { 0xaf, 0xfa, 0xca, 0x82, 0x31, 0x91, 0x30, 0x39 } }
#define LOOM_WV_IID_ICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler { 0xb99369f3, 0x9b11, 0x47b5, { 0xbc, 0x6f, 0x8e, 0x78, 0x95, 0xfc, 0xea, 0x17 } }
#define LOOM_WV_IID_ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler { 0x4e8a3389, 0xc9d8, 0x4bd2, { 0xb6, 0xb5, 0x12, 0x4f, 0xee, 0x6c, 0xc1, 0x4d } }
#define LOOM_WV_IID_ICoreWebView2CreateCoreWebView2ControllerCompletedHandler { 0x6c4819f3, 0xc9b7, 0x4260, { 0x81, 0x27, 0xc9, 0xf5, 0xbd, 0xe7, 0xf6, 0x8c } }



/* ICoreWebView2EnvironmentOptions  IID=2fde08a8-1e9a-4766-8c05-95a9ceb9d1c5  base=IUnknown */
struct LoomWvICoreWebView2EnvironmentOptions {
    const LoomWvICoreWebView2EnvironmentOptionsVtbl *lpVtbl;
};
struct LoomWvICoreWebView2EnvironmentOptionsVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_AdditionalBrowserArguments)(LoomWvICoreWebView2EnvironmentOptions *self, wchar_t **value);
    LoomWvHresult (__stdcall *put_AdditionalBrowserArguments)(LoomWvICoreWebView2EnvironmentOptions *self, const wchar_t *value);
    LoomWvHresult (__stdcall *get_Language)(LoomWvICoreWebView2EnvironmentOptions *self, wchar_t **value);
    LoomWvHresult (__stdcall *put_Language)(LoomWvICoreWebView2EnvironmentOptions *self, const wchar_t *value);
    LoomWvHresult (__stdcall *get_TargetCompatibleBrowserVersion)(LoomWvICoreWebView2EnvironmentOptions *self, wchar_t **value);
    LoomWvHresult (__stdcall *put_TargetCompatibleBrowserVersion)(LoomWvICoreWebView2EnvironmentOptions *self, const wchar_t *value);
    LoomWvHresult (__stdcall *get_AllowSingleSignOnUsingOSPrimaryAccount)(LoomWvICoreWebView2EnvironmentOptions *self, LoomWvBool *allow);
    LoomWvHresult (__stdcall *put_AllowSingleSignOnUsingOSPrimaryAccount)(LoomWvICoreWebView2EnvironmentOptions *self, LoomWvBool allow);
};

/* ICoreWebView2Environment  IID=b96d755e-0319-4e92-a296-23436f46a1fc  base=IUnknown */
struct LoomWvICoreWebView2Environment {
    const LoomWvICoreWebView2EnvironmentVtbl *lpVtbl;
};
struct LoomWvICoreWebView2EnvironmentVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *CreateCoreWebView2Controller)(LoomWvICoreWebView2Environment *self, void *parentWindow, LoomWvICoreWebView2CreateCoreWebView2ControllerCompletedHandler *handler);
    LoomWvHresult (__stdcall *CreateWebResourceResponse)(LoomWvICoreWebView2Environment *self, LoomWvIStream *content, int statusCode, const wchar_t *reasonPhrase, const wchar_t *headers, LoomWvICoreWebView2WebResourceResponse **response);
    LoomWvHresult (__stdcall *get_BrowserVersionString)(LoomWvICoreWebView2Environment *self, wchar_t **versionInfo);
    LoomWvHresult (__stdcall *add_NewBrowserVersionAvailable)(LoomWvICoreWebView2Environment *self, LoomWvICoreWebView2NewBrowserVersionAvailableEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_NewBrowserVersionAvailable)(LoomWvICoreWebView2Environment *self, LoomWvEventToken token);
};

/* ICoreWebView2Environment2  IID=41f3632b-5ef4-404f-ad82-2d606c5a9a21  base=ICoreWebView2Environment */
struct LoomWvICoreWebView2Environment2 {
    const LoomWvICoreWebView2Environment2Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2Environment2Vtbl {
    LoomWvICoreWebView2EnvironmentVtbl base;
    LoomWvHresult (__stdcall *CreateWebResourceRequest)(LoomWvICoreWebView2Environment2 *self, const wchar_t *uri, const wchar_t *Method, LoomWvIStream *postData, const wchar_t *Headers, LoomWvICoreWebView2WebResourceRequest **value);
};

/* ICoreWebView2Environment3  IID=80a22ae3-be7c-4ce2-afe1-5a50056cdeeb  base=ICoreWebView2Environment2 */
struct LoomWvICoreWebView2Environment3 {
    const LoomWvICoreWebView2Environment3Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2Environment3Vtbl {
    LoomWvICoreWebView2Environment2Vtbl base;
    LoomWvHresult (__stdcall *CreateCoreWebView2CompositionController)(LoomWvICoreWebView2Environment3 *self, void *ParentWindow, LoomWvICoreWebView2CreateCoreWebView2CompositionControllerCompletedHandler *handler);
    LoomWvHresult (__stdcall *CreateCoreWebView2PointerInfo)(LoomWvICoreWebView2Environment3 *self, LoomWvICoreWebView2PointerInfo **value);
};

/* ICoreWebView2Environment4  IID=20944379-6dcf-41d6-a0a0-abc0fc50de0d  base=ICoreWebView2Environment3 */
struct LoomWvICoreWebView2Environment4 {
    const LoomWvICoreWebView2Environment4Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2Environment4Vtbl {
    LoomWvICoreWebView2Environment3Vtbl base;
    LoomWvHresult (__stdcall *GetAutomationProviderForWindow)(LoomWvICoreWebView2Environment4 *self, void *hwnd, LoomWvIUnknown **value);
};

/* ICoreWebView2Environment5  IID=319e423d-e0d7-4b8d-9254-ae9475de9b17  base=ICoreWebView2Environment4 */
struct LoomWvICoreWebView2Environment5 {
    const LoomWvICoreWebView2Environment5Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2Environment5Vtbl {
    LoomWvICoreWebView2Environment4Vtbl base;
    LoomWvHresult (__stdcall *add_BrowserProcessExited)(LoomWvICoreWebView2Environment5 *self, LoomWvICoreWebView2BrowserProcessExitedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_BrowserProcessExited)(LoomWvICoreWebView2Environment5 *self, LoomWvEventToken token);
};

/* ICoreWebView2Environment6  IID=e59ee362-acbd-4857-9a8e-d3644d9459a9  base=ICoreWebView2Environment5 */
struct LoomWvICoreWebView2Environment6 {
    const LoomWvICoreWebView2Environment6Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2Environment6Vtbl {
    LoomWvICoreWebView2Environment5Vtbl base;
    LoomWvHresult (__stdcall *CreatePrintSettings)(LoomWvICoreWebView2Environment6 *self, LoomWvICoreWebView2PrintSettings **value);
};

/* ICoreWebView2Environment7  IID=43c22296-3bbd-43a4-9c00-5c0df6dd29a2  base=ICoreWebView2Environment6 */
struct LoomWvICoreWebView2Environment7 {
    const LoomWvICoreWebView2Environment7Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2Environment7Vtbl {
    LoomWvICoreWebView2Environment6Vtbl base;
    LoomWvHresult (__stdcall *get_UserDataFolder)(LoomWvICoreWebView2Environment7 *self, wchar_t **value);
};

/* ICoreWebView2Controller  IID=4d00c0d1-9434-4eb6-8078-8697a560334f  base=IUnknown */
struct LoomWvICoreWebView2Controller {
    const LoomWvICoreWebView2ControllerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2ControllerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_IsVisible)(LoomWvICoreWebView2Controller *self, LoomWvBool *isVisible);
    LoomWvHresult (__stdcall *put_IsVisible)(LoomWvICoreWebView2Controller *self, LoomWvBool isVisible);
    LoomWvHresult (__stdcall *get_Bounds)(LoomWvICoreWebView2Controller *self, LoomWvRect *bounds);
    LoomWvHresult (__stdcall *put_Bounds)(LoomWvICoreWebView2Controller *self, LoomWvRect bounds);
    LoomWvHresult (__stdcall *get_ZoomFactor)(LoomWvICoreWebView2Controller *self, double *zoomFactor);
    LoomWvHresult (__stdcall *put_ZoomFactor)(LoomWvICoreWebView2Controller *self, double zoomFactor);
    LoomWvHresult (__stdcall *add_ZoomFactorChanged)(LoomWvICoreWebView2Controller *self, LoomWvICoreWebView2ZoomFactorChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_ZoomFactorChanged)(LoomWvICoreWebView2Controller *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *SetBoundsAndZoomFactor)(LoomWvICoreWebView2Controller *self, LoomWvRect bounds, double zoomFactor);
    LoomWvHresult (__stdcall *MoveFocus)(LoomWvICoreWebView2Controller *self, int reason);
    LoomWvHresult (__stdcall *add_MoveFocusRequested)(LoomWvICoreWebView2Controller *self, LoomWvICoreWebView2MoveFocusRequestedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_MoveFocusRequested)(LoomWvICoreWebView2Controller *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_GotFocus)(LoomWvICoreWebView2Controller *self, LoomWvICoreWebView2FocusChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_GotFocus)(LoomWvICoreWebView2Controller *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_LostFocus)(LoomWvICoreWebView2Controller *self, LoomWvICoreWebView2FocusChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_LostFocus)(LoomWvICoreWebView2Controller *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_AcceleratorKeyPressed)(LoomWvICoreWebView2Controller *self, LoomWvICoreWebView2AcceleratorKeyPressedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_AcceleratorKeyPressed)(LoomWvICoreWebView2Controller *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *get_ParentWindow)(LoomWvICoreWebView2Controller *self, void **parentWindow);
    LoomWvHresult (__stdcall *put_ParentWindow)(LoomWvICoreWebView2Controller *self, void *parentWindow);
    LoomWvHresult (__stdcall *NotifyParentWindowPositionChanged)(LoomWvICoreWebView2Controller *self);
    LoomWvHresult (__stdcall *Close)(LoomWvICoreWebView2Controller *self);
    LoomWvHresult (__stdcall *get_CoreWebView2)(LoomWvICoreWebView2Controller *self, LoomWvICoreWebView2 **coreWebView2);
};

/* ICoreWebView2Settings  IID=e562e4f0-d7fa-43ac-8d71-c05150499f00  base=IUnknown */
struct LoomWvICoreWebView2Settings {
    const LoomWvICoreWebView2SettingsVtbl *lpVtbl;
};
struct LoomWvICoreWebView2SettingsVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_IsScriptEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool *isScriptEnabled);
    LoomWvHresult (__stdcall *put_IsScriptEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool isScriptEnabled);
    LoomWvHresult (__stdcall *get_IsWebMessageEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool *isWebMessageEnabled);
    LoomWvHresult (__stdcall *put_IsWebMessageEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool isWebMessageEnabled);
    LoomWvHresult (__stdcall *get_AreDefaultScriptDialogsEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool *areDefaultScriptDialogsEnabled);
    LoomWvHresult (__stdcall *put_AreDefaultScriptDialogsEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool areDefaultScriptDialogsEnabled);
    LoomWvHresult (__stdcall *get_IsStatusBarEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool *isStatusBarEnabled);
    LoomWvHresult (__stdcall *put_IsStatusBarEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool isStatusBarEnabled);
    LoomWvHresult (__stdcall *get_AreDevToolsEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool *areDevToolsEnabled);
    LoomWvHresult (__stdcall *put_AreDevToolsEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool areDevToolsEnabled);
    LoomWvHresult (__stdcall *get_AreDefaultContextMenusEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool *enabled);
    LoomWvHresult (__stdcall *put_AreDefaultContextMenusEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool enabled);
    LoomWvHresult (__stdcall *get_AreHostObjectsAllowed)(LoomWvICoreWebView2Settings *self, LoomWvBool *allowed);
    LoomWvHresult (__stdcall *put_AreHostObjectsAllowed)(LoomWvICoreWebView2Settings *self, LoomWvBool allowed);
    LoomWvHresult (__stdcall *get_IsZoomControlEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool *enabled);
    LoomWvHresult (__stdcall *put_IsZoomControlEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool enabled);
    LoomWvHresult (__stdcall *get_IsBuiltInErrorPageEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool *enabled);
    LoomWvHresult (__stdcall *put_IsBuiltInErrorPageEnabled)(LoomWvICoreWebView2Settings *self, LoomWvBool enabled);
};

/* ICoreWebView2  IID=76eceacb-0462-4d94-ac83-423a6793775e  base=IUnknown */
struct LoomWvICoreWebView2 {
    const LoomWvICoreWebView2Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2Vtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_Settings)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2Settings **settings);
    LoomWvHresult (__stdcall *get_Source)(LoomWvICoreWebView2 *self, wchar_t **uri);
    LoomWvHresult (__stdcall *Navigate)(LoomWvICoreWebView2 *self, const wchar_t *uri);
    LoomWvHresult (__stdcall *NavigateToString)(LoomWvICoreWebView2 *self, const wchar_t *htmlContent);
    LoomWvHresult (__stdcall *add_NavigationStarting)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2NavigationStartingEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_NavigationStarting)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_ContentLoading)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2ContentLoadingEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_ContentLoading)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_SourceChanged)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2SourceChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_SourceChanged)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_HistoryChanged)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2HistoryChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_HistoryChanged)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_NavigationCompleted)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2NavigationCompletedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_NavigationCompleted)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_FrameNavigationStarting)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2NavigationStartingEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_FrameNavigationStarting)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_FrameNavigationCompleted)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2NavigationCompletedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_FrameNavigationCompleted)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_ScriptDialogOpening)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2ScriptDialogOpeningEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_ScriptDialogOpening)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_PermissionRequested)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2PermissionRequestedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_PermissionRequested)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_ProcessFailed)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2ProcessFailedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_ProcessFailed)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *AddScriptToExecuteOnDocumentCreated)(LoomWvICoreWebView2 *self, const wchar_t *javaScript, LoomWvICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler *handler);
    LoomWvHresult (__stdcall *RemoveScriptToExecuteOnDocumentCreated)(LoomWvICoreWebView2 *self, const wchar_t *id);
    LoomWvHresult (__stdcall *ExecuteScript)(LoomWvICoreWebView2 *self, const wchar_t *javaScript, LoomWvICoreWebView2ExecuteScriptCompletedHandler *handler);
    LoomWvHresult (__stdcall *CapturePreview)(LoomWvICoreWebView2 *self, int imageFormat, LoomWvIStream *imageStream, LoomWvICoreWebView2CapturePreviewCompletedHandler *handler);
    LoomWvHresult (__stdcall *Reload)(LoomWvICoreWebView2 *self);
    LoomWvHresult (__stdcall *PostWebMessageAsJson)(LoomWvICoreWebView2 *self, const wchar_t *webMessageAsJson);
    LoomWvHresult (__stdcall *PostWebMessageAsString)(LoomWvICoreWebView2 *self, const wchar_t *webMessageAsString);
    LoomWvHresult (__stdcall *add_WebMessageReceived)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2WebMessageReceivedEventHandler *handler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_WebMessageReceived)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *CallDevToolsProtocolMethod)(LoomWvICoreWebView2 *self, const wchar_t *methodName, const wchar_t *parametersAsJson, LoomWvICoreWebView2CallDevToolsProtocolMethodCompletedHandler *handler);
    LoomWvHresult (__stdcall *get_BrowserProcessId)(LoomWvICoreWebView2 *self, LoomWvUint32 *value);
    LoomWvHresult (__stdcall *get_CanGoBack)(LoomWvICoreWebView2 *self, LoomWvBool *canGoBack);
    LoomWvHresult (__stdcall *get_CanGoForward)(LoomWvICoreWebView2 *self, LoomWvBool *canGoForward);
    LoomWvHresult (__stdcall *GoBack)(LoomWvICoreWebView2 *self);
    LoomWvHresult (__stdcall *GoForward)(LoomWvICoreWebView2 *self);
    LoomWvHresult (__stdcall *GetDevToolsProtocolEventReceiver)(LoomWvICoreWebView2 *self, const wchar_t *eventName, LoomWvICoreWebView2DevToolsProtocolEventReceiver **receiver);
    LoomWvHresult (__stdcall *Stop)(LoomWvICoreWebView2 *self);
    LoomWvHresult (__stdcall *add_NewWindowRequested)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2NewWindowRequestedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_NewWindowRequested)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_DocumentTitleChanged)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2DocumentTitleChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_DocumentTitleChanged)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *get_DocumentTitle)(LoomWvICoreWebView2 *self, wchar_t **title);
    LoomWvHresult (__stdcall *AddHostObjectToScript)(LoomWvICoreWebView2 *self, const wchar_t *name, void *object);
    LoomWvHresult (__stdcall *RemoveHostObjectFromScript)(LoomWvICoreWebView2 *self, const wchar_t *name);
    LoomWvHresult (__stdcall *OpenDevToolsWindow)(LoomWvICoreWebView2 *self);
    LoomWvHresult (__stdcall *add_ContainsFullScreenElementChanged)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2ContainsFullScreenElementChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_ContainsFullScreenElementChanged)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *get_ContainsFullScreenElement)(LoomWvICoreWebView2 *self, LoomWvBool *containsFullScreenElement);
    LoomWvHresult (__stdcall *add_WebResourceRequested)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2WebResourceRequestedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_WebResourceRequested)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *AddWebResourceRequestedFilter)(LoomWvICoreWebView2 *self, const wchar_t *uri, int resourceContext);
    LoomWvHresult (__stdcall *RemoveWebResourceRequestedFilter)(LoomWvICoreWebView2 *self, const wchar_t *uri, int resourceContext);
    LoomWvHresult (__stdcall *add_WindowCloseRequested)(LoomWvICoreWebView2 *self, LoomWvICoreWebView2WindowCloseRequestedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_WindowCloseRequested)(LoomWvICoreWebView2 *self, LoomWvEventToken token);
};

/* ICoreWebView2_2  IID=9E8F0CF8-E670-4B5E-B2BC-73E061E3184C  base=ICoreWebView2 */
struct LoomWvICoreWebView2_2 {
    const LoomWvICoreWebView2_2Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_2Vtbl {
    LoomWvICoreWebView2Vtbl base;
    LoomWvHresult (__stdcall *add_WebResourceResponseReceived)(LoomWvICoreWebView2_2 *self, LoomWvICoreWebView2WebResourceResponseReceivedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_WebResourceResponseReceived)(LoomWvICoreWebView2_2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *NavigateWithWebResourceRequest)(LoomWvICoreWebView2_2 *self, LoomWvICoreWebView2WebResourceRequest *request);
    LoomWvHresult (__stdcall *add_DOMContentLoaded)(LoomWvICoreWebView2_2 *self, LoomWvICoreWebView2DOMContentLoadedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_DOMContentLoaded)(LoomWvICoreWebView2_2 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *get_CookieManager)(LoomWvICoreWebView2_2 *self, LoomWvICoreWebView2CookieManager **cookieManager);
    LoomWvHresult (__stdcall *get_Environment)(LoomWvICoreWebView2_2 *self, LoomWvICoreWebView2Environment **environment);
};

/* ICoreWebView2_3  IID=A0D6DF20-3B92-416D-AA0C-437A9C727857  base=ICoreWebView2_2 */
struct LoomWvICoreWebView2_3 {
    const LoomWvICoreWebView2_3Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_3Vtbl {
    LoomWvICoreWebView2_2Vtbl base;
    LoomWvHresult (__stdcall *TrySuspend)(LoomWvICoreWebView2_3 *self, LoomWvICoreWebView2TrySuspendCompletedHandler *handler);
    LoomWvHresult (__stdcall *Resume)(LoomWvICoreWebView2_3 *self);
    LoomWvHresult (__stdcall *get_IsSuspended)(LoomWvICoreWebView2_3 *self, LoomWvBool *isSuspended);
    LoomWvHresult (__stdcall *SetVirtualHostNameToFolderMapping)(LoomWvICoreWebView2_3 *self, const wchar_t *hostName, const wchar_t *folderPath, int accessKind);
    LoomWvHresult (__stdcall *ClearVirtualHostNameToFolderMapping)(LoomWvICoreWebView2_3 *self, const wchar_t *hostName);
};

/* ICoreWebView2_4  IID=20d02d59-6df2-42dc-bd06-f98a694b1302  base=ICoreWebView2_3 */
struct LoomWvICoreWebView2_4 {
    const LoomWvICoreWebView2_4Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_4Vtbl {
    LoomWvICoreWebView2_3Vtbl base;
    LoomWvHresult (__stdcall *add_FrameCreated)(LoomWvICoreWebView2_4 *self, LoomWvICoreWebView2FrameCreatedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_FrameCreated)(LoomWvICoreWebView2_4 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *add_DownloadStarting)(LoomWvICoreWebView2_4 *self, LoomWvICoreWebView2DownloadStartingEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_DownloadStarting)(LoomWvICoreWebView2_4 *self, LoomWvEventToken token);
};

/* ICoreWebView2_5  IID=bedb11b8-d63c-11eb-b8bc-0242ac130003  base=ICoreWebView2_4 */
struct LoomWvICoreWebView2_5 {
    const LoomWvICoreWebView2_5Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_5Vtbl {
    LoomWvICoreWebView2_4Vtbl base;
    LoomWvHresult (__stdcall *add_ClientCertificateRequested)(LoomWvICoreWebView2_5 *self, LoomWvICoreWebView2ClientCertificateRequestedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_ClientCertificateRequested)(LoomWvICoreWebView2_5 *self, LoomWvEventToken token);
};

/* ICoreWebView2_6  IID=499aadac-d92c-4589-8a75-111bfc167795  base=ICoreWebView2_5 */
struct LoomWvICoreWebView2_6 {
    const LoomWvICoreWebView2_6Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_6Vtbl {
    LoomWvICoreWebView2_5Vtbl base;
    LoomWvHresult (__stdcall *OpenTaskManagerWindow)(LoomWvICoreWebView2_6 *self);
};

/* ICoreWebView2_7  IID=79c24d83-09a3-45ae-9418-487f32a58740  base=ICoreWebView2_6 */
struct LoomWvICoreWebView2_7 {
    const LoomWvICoreWebView2_7Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_7Vtbl {
    LoomWvICoreWebView2_6Vtbl base;
    LoomWvHresult (__stdcall *PrintToPdf)(LoomWvICoreWebView2_7 *self, const wchar_t *ResultFilePath, LoomWvICoreWebView2PrintSettings *printSettings, LoomWvICoreWebView2PrintToPdfCompletedHandler *handler);
};

/* ICoreWebView2_8  IID=E9632730-6E1E-43AB-B7B8-7B2C9E62E094  base=ICoreWebView2_7 */
struct LoomWvICoreWebView2_8 {
    const LoomWvICoreWebView2_8Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_8Vtbl {
    LoomWvICoreWebView2_7Vtbl base;
    LoomWvHresult (__stdcall *add_IsMutedChanged)(LoomWvICoreWebView2_8 *self, LoomWvICoreWebView2IsMutedChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_IsMutedChanged)(LoomWvICoreWebView2_8 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *get_IsMuted)(LoomWvICoreWebView2_8 *self, LoomWvBool *value);
    LoomWvHresult (__stdcall *put_IsMuted)(LoomWvICoreWebView2_8 *self, LoomWvBool value);
    LoomWvHresult (__stdcall *add_IsDocumentPlayingAudioChanged)(LoomWvICoreWebView2_8 *self, LoomWvICoreWebView2IsDocumentPlayingAudioChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_IsDocumentPlayingAudioChanged)(LoomWvICoreWebView2_8 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *get_IsDocumentPlayingAudio)(LoomWvICoreWebView2_8 *self, LoomWvBool *value);
};

/* ICoreWebView2_9  IID=4d7b2eab-9fdc-468d-b998-a9260b5ed651  base=ICoreWebView2_8 */
struct LoomWvICoreWebView2_9 {
    const LoomWvICoreWebView2_9Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_9Vtbl {
    LoomWvICoreWebView2_8Vtbl base;
    LoomWvHresult (__stdcall *add_IsDefaultDownloadDialogOpenChanged)(LoomWvICoreWebView2_9 *self, LoomWvICoreWebView2IsDefaultDownloadDialogOpenChangedEventHandler *handler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_IsDefaultDownloadDialogOpenChanged)(LoomWvICoreWebView2_9 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *get_IsDefaultDownloadDialogOpen)(LoomWvICoreWebView2_9 *self, LoomWvBool *value);
    LoomWvHresult (__stdcall *OpenDefaultDownloadDialog)(LoomWvICoreWebView2_9 *self);
    LoomWvHresult (__stdcall *CloseDefaultDownloadDialog)(LoomWvICoreWebView2_9 *self);
    LoomWvHresult (__stdcall *get_DefaultDownloadDialogCornerAlignment)(LoomWvICoreWebView2_9 *self, int *value);
    LoomWvHresult (__stdcall *put_DefaultDownloadDialogCornerAlignment)(LoomWvICoreWebView2_9 *self, int value);
    LoomWvHresult (__stdcall *get_DefaultDownloadDialogMargin)(LoomWvICoreWebView2_9 *self, LoomWvPoint *value);
    LoomWvHresult (__stdcall *put_DefaultDownloadDialogMargin)(LoomWvICoreWebView2_9 *self, LoomWvPoint value);
};

/* ICoreWebView2_10  IID=b1690564-6f5a-4983-8e48-31d1143fecdb  base=ICoreWebView2_9 */
struct LoomWvICoreWebView2_10 {
    const LoomWvICoreWebView2_10Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_10Vtbl {
    LoomWvICoreWebView2_9Vtbl base;
    LoomWvHresult (__stdcall *add_BasicAuthenticationRequested)(LoomWvICoreWebView2_10 *self, LoomWvICoreWebView2BasicAuthenticationRequestedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_BasicAuthenticationRequested)(LoomWvICoreWebView2_10 *self, LoomWvEventToken token);
};

/* ICoreWebView2_11  IID=0be78e56-c193-4051-b943-23b460c08bdb  base=ICoreWebView2_10 */
struct LoomWvICoreWebView2_11 {
    const LoomWvICoreWebView2_11Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_11Vtbl {
    LoomWvICoreWebView2_10Vtbl base;
    LoomWvHresult (__stdcall *CallDevToolsProtocolMethodForSession)(LoomWvICoreWebView2_11 *self, const wchar_t *sessionId, const wchar_t *methodName, const wchar_t *parametersAsJson, LoomWvICoreWebView2CallDevToolsProtocolMethodCompletedHandler *handler);
    LoomWvHresult (__stdcall *add_ContextMenuRequested)(LoomWvICoreWebView2_11 *self, LoomWvICoreWebView2ContextMenuRequestedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_ContextMenuRequested)(LoomWvICoreWebView2_11 *self, LoomWvEventToken token);
};

/* ICoreWebView2_12  IID=35D69927-BCFA-4566-9349-6B3E0D154CAC  base=ICoreWebView2_11 */
struct LoomWvICoreWebView2_12 {
    const LoomWvICoreWebView2_12Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_12Vtbl {
    LoomWvICoreWebView2_11Vtbl base;
    LoomWvHresult (__stdcall *add_StatusBarTextChanged)(LoomWvICoreWebView2_12 *self, LoomWvICoreWebView2StatusBarTextChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_StatusBarTextChanged)(LoomWvICoreWebView2_12 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *get_StatusBarText)(LoomWvICoreWebView2_12 *self, wchar_t **value);
};

/* ICoreWebView2_13  IID=f75f09a8-667e-4983-88d6-c8773f315e84  base=ICoreWebView2_12 */
struct LoomWvICoreWebView2_13 {
    const LoomWvICoreWebView2_13Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_13Vtbl {
    LoomWvICoreWebView2_12Vtbl base;
    LoomWvHresult (__stdcall *get_Profile)(LoomWvICoreWebView2_13 *self, LoomWvICoreWebView2Profile **value);
};

/* ICoreWebView2_14  IID=6daa4f10-4a90-4753-8898-77c5df534165  base=ICoreWebView2_13 */
struct LoomWvICoreWebView2_14 {
    const LoomWvICoreWebView2_14Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_14Vtbl {
    LoomWvICoreWebView2_13Vtbl base;
    LoomWvHresult (__stdcall *add_ServerCertificateErrorDetected)(LoomWvICoreWebView2_14 *self, LoomWvICoreWebView2ServerCertificateErrorDetectedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_ServerCertificateErrorDetected)(LoomWvICoreWebView2_14 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *ClearServerCertificateErrorActions)(LoomWvICoreWebView2_14 *self, LoomWvICoreWebView2ClearServerCertificateErrorActionsCompletedHandler *handler);
};

/* ICoreWebView2_15  IID=517B2D1D-7DAE-4A66-A4F4-10352FFB9518  base=ICoreWebView2_14 */
struct LoomWvICoreWebView2_15 {
    const LoomWvICoreWebView2_15Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_15Vtbl {
    LoomWvICoreWebView2_14Vtbl base;
    LoomWvHresult (__stdcall *add_FaviconChanged)(LoomWvICoreWebView2_15 *self, LoomWvICoreWebView2FaviconChangedEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_FaviconChanged)(LoomWvICoreWebView2_15 *self, LoomWvEventToken token);
    LoomWvHresult (__stdcall *get_FaviconUri)(LoomWvICoreWebView2_15 *self, wchar_t **value);
    LoomWvHresult (__stdcall *GetFavicon)(LoomWvICoreWebView2_15 *self, int format, LoomWvICoreWebView2GetFaviconCompletedHandler *completedHandler);
};

/* ICoreWebView2_16  IID=0EB34DC9-9F91-41E1-8639-95CD5943906B  base=ICoreWebView2_15 */
struct LoomWvICoreWebView2_16 {
    const LoomWvICoreWebView2_16Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_16Vtbl {
    LoomWvICoreWebView2_15Vtbl base;
    LoomWvHresult (__stdcall *Print)(LoomWvICoreWebView2_16 *self, LoomWvICoreWebView2PrintSettings *printSettings, LoomWvICoreWebView2PrintCompletedHandler *handler);
    LoomWvHresult (__stdcall *ShowPrintUI)(LoomWvICoreWebView2_16 *self, int printDialogKind);
    LoomWvHresult (__stdcall *PrintToPdfStream)(LoomWvICoreWebView2_16 *self, LoomWvICoreWebView2PrintSettings *printSettings, LoomWvICoreWebView2PrintToPdfStreamCompletedHandler *handler);
};

/* ICoreWebView2_17  IID=702e75d4-fd44-434d-9d70-1a68a6b1192a  base=ICoreWebView2_16 */
struct LoomWvICoreWebView2_17 {
    const LoomWvICoreWebView2_17Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_17Vtbl {
    LoomWvICoreWebView2_16Vtbl base;
    LoomWvHresult (__stdcall *PostSharedBufferToScript)(LoomWvICoreWebView2_17 *self, LoomWvICoreWebView2SharedBuffer *sharedBuffer, int access, const wchar_t *additionalDataAsJson);
};

/* ICoreWebView2_18  IID=7a626017-28be-49b2-b865-3ba2b3522d90  base=ICoreWebView2_17 */
struct LoomWvICoreWebView2_18 {
    const LoomWvICoreWebView2_18Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_18Vtbl {
    LoomWvICoreWebView2_17Vtbl base;
    LoomWvHresult (__stdcall *add_LaunchingExternalUriScheme)(LoomWvICoreWebView2_18 *self, LoomWvICoreWebView2LaunchingExternalUriSchemeEventHandler *eventHandler, LoomWvEventToken *token);
    LoomWvHresult (__stdcall *remove_LaunchingExternalUriScheme)(LoomWvICoreWebView2_18 *self, LoomWvEventToken token);
};

/* ICoreWebView2_19  IID=6921f954-79b0-437f-a997-c85811897c68  base=ICoreWebView2_18 */
struct LoomWvICoreWebView2_19 {
    const LoomWvICoreWebView2_19Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_19Vtbl {
    LoomWvICoreWebView2_18Vtbl base;
    LoomWvHresult (__stdcall *get_MemoryUsageTargetLevel)(LoomWvICoreWebView2_19 *self, int *value);
    LoomWvHresult (__stdcall *put_MemoryUsageTargetLevel)(LoomWvICoreWebView2_19 *self, int value);
};

/* ICoreWebView2_20  IID=b4bc1926-7305-11ee-b962-0242ac120002  base=ICoreWebView2_19 */
struct LoomWvICoreWebView2_20 {
    const LoomWvICoreWebView2_20Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_20Vtbl {
    LoomWvICoreWebView2_19Vtbl base;
    LoomWvHresult (__stdcall *get_FrameId)(LoomWvICoreWebView2_20 *self, LoomWvUint32 *value);
};

/* ICoreWebView2_21  IID=c4980dea-587b-43b9-8143-3ef3bf552d95  base=ICoreWebView2_20 */
struct LoomWvICoreWebView2_21 {
    const LoomWvICoreWebView2_21Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_21Vtbl {
    LoomWvICoreWebView2_20Vtbl base;
    LoomWvHresult (__stdcall *ExecuteScriptWithResult)(LoomWvICoreWebView2_21 *self, const wchar_t *javaScript, LoomWvICoreWebView2ExecuteScriptWithResultCompletedHandler *handler);
};

/* ICoreWebView2_22  IID=db75dfc7-a857-4632-a398-6969dde26c0a  base=ICoreWebView2_21 */
struct LoomWvICoreWebView2_22 {
    const LoomWvICoreWebView2_22Vtbl *lpVtbl;
};
struct LoomWvICoreWebView2_22Vtbl {
    LoomWvICoreWebView2_21Vtbl base;
    LoomWvHresult (__stdcall *AddWebResourceRequestedFilterWithRequestSourceKinds)(LoomWvICoreWebView2_22 *self, const wchar_t *uri, int ResourceContext, unsigned int requestSourceKinds);
    LoomWvHresult (__stdcall *RemoveWebResourceRequestedFilterWithRequestSourceKinds)(LoomWvICoreWebView2_22 *self, const wchar_t *uri, int ResourceContext, unsigned int requestSourceKinds);
};

/* ICoreWebView2WebResourceRequestedEventArgs  IID=453e667f-12c7-49d4-be6d-ddbe7956f57a  base=IUnknown */
struct LoomWvICoreWebView2WebResourceRequestedEventArgs {
    const LoomWvICoreWebView2WebResourceRequestedEventArgsVtbl *lpVtbl;
};
struct LoomWvICoreWebView2WebResourceRequestedEventArgsVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_Request)(LoomWvICoreWebView2WebResourceRequestedEventArgs *self, LoomWvICoreWebView2WebResourceRequest **request);
    LoomWvHresult (__stdcall *get_Response)(LoomWvICoreWebView2WebResourceRequestedEventArgs *self, LoomWvICoreWebView2WebResourceResponse **response);
    LoomWvHresult (__stdcall *put_Response)(LoomWvICoreWebView2WebResourceRequestedEventArgs *self, LoomWvICoreWebView2WebResourceResponse *response);
    LoomWvHresult (__stdcall *GetDeferral)(LoomWvICoreWebView2WebResourceRequestedEventArgs *self, LoomWvICoreWebView2Deferral **deferral);
    LoomWvHresult (__stdcall *get_ResourceContext)(LoomWvICoreWebView2WebResourceRequestedEventArgs *self, int *context);
};

/* ICoreWebView2WebResourceRequest  IID=97055cd4-512c-4264-8b5f-e3f446cea6a5  base=IUnknown */
struct LoomWvICoreWebView2WebResourceRequest {
    const LoomWvICoreWebView2WebResourceRequestVtbl *lpVtbl;
};
struct LoomWvICoreWebView2WebResourceRequestVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_Uri)(LoomWvICoreWebView2WebResourceRequest *self, wchar_t **uri);
    LoomWvHresult (__stdcall *put_Uri)(LoomWvICoreWebView2WebResourceRequest *self, const wchar_t *uri);
    LoomWvHresult (__stdcall *get_Method)(LoomWvICoreWebView2WebResourceRequest *self, wchar_t **method);
    LoomWvHresult (__stdcall *put_Method)(LoomWvICoreWebView2WebResourceRequest *self, const wchar_t *method);
    LoomWvHresult (__stdcall *get_Content)(LoomWvICoreWebView2WebResourceRequest *self, LoomWvIStream **content);
    LoomWvHresult (__stdcall *put_Content)(LoomWvICoreWebView2WebResourceRequest *self, LoomWvIStream *content);
    LoomWvHresult (__stdcall *get_Headers)(LoomWvICoreWebView2WebResourceRequest *self, LoomWvICoreWebView2HttpRequestHeaders **headers);
};

/* ICoreWebView2WebResourceResponse  IID=aafcc94f-fa27-48fd-97df-830ef75aaec9  base=IUnknown */
struct LoomWvICoreWebView2WebResourceResponse {
    const LoomWvICoreWebView2WebResourceResponseVtbl *lpVtbl;
};
struct LoomWvICoreWebView2WebResourceResponseVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_Content)(LoomWvICoreWebView2WebResourceResponse *self, LoomWvIStream **content);
    LoomWvHresult (__stdcall *put_Content)(LoomWvICoreWebView2WebResourceResponse *self, LoomWvIStream *content);
    LoomWvHresult (__stdcall *get_Headers)(LoomWvICoreWebView2WebResourceResponse *self, LoomWvICoreWebView2HttpResponseHeaders **headers);
    LoomWvHresult (__stdcall *get_StatusCode)(LoomWvICoreWebView2WebResourceResponse *self, int *statusCode);
    LoomWvHresult (__stdcall *put_StatusCode)(LoomWvICoreWebView2WebResourceResponse *self, int statusCode);
    LoomWvHresult (__stdcall *get_ReasonPhrase)(LoomWvICoreWebView2WebResourceResponse *self, wchar_t **reasonPhrase);
    LoomWvHresult (__stdcall *put_ReasonPhrase)(LoomWvICoreWebView2WebResourceResponse *self, const wchar_t *reasonPhrase);
};

/* ICoreWebView2HttpResponseHeaders  IID=03c5ff5a-9b45-4a88-881c-89a9f328619c  base=IUnknown */
struct LoomWvICoreWebView2HttpResponseHeaders {
    const LoomWvICoreWebView2HttpResponseHeadersVtbl *lpVtbl;
};
struct LoomWvICoreWebView2HttpResponseHeadersVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *AppendHeader)(LoomWvICoreWebView2HttpResponseHeaders *self, const wchar_t *name, const wchar_t *value);
    LoomWvHresult (__stdcall *Contains)(LoomWvICoreWebView2HttpResponseHeaders *self, const wchar_t *name, LoomWvBool *value);
    LoomWvHresult (__stdcall *GetHeader)(LoomWvICoreWebView2HttpResponseHeaders *self, const wchar_t *name, wchar_t **value);
    LoomWvHresult (__stdcall *GetHeaders)(LoomWvICoreWebView2HttpResponseHeaders *self, const wchar_t *name, LoomWvICoreWebView2HttpHeadersCollectionIterator **value);
    LoomWvHresult (__stdcall *GetIterator)(LoomWvICoreWebView2HttpResponseHeaders *self, LoomWvICoreWebView2HttpHeadersCollectionIterator **value);
};

/* ICoreWebView2NavigationStartingEventArgs  IID=5b495469-e119-438a-9b18-7604f25f2e49  base=IUnknown */
struct LoomWvICoreWebView2NavigationStartingEventArgs {
    const LoomWvICoreWebView2NavigationStartingEventArgsVtbl *lpVtbl;
};
struct LoomWvICoreWebView2NavigationStartingEventArgsVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_Uri)(LoomWvICoreWebView2NavigationStartingEventArgs *self, wchar_t **uri);
    LoomWvHresult (__stdcall *get_IsUserInitiated)(LoomWvICoreWebView2NavigationStartingEventArgs *self, LoomWvBool *isUserInitiated);
    LoomWvHresult (__stdcall *get_IsRedirected)(LoomWvICoreWebView2NavigationStartingEventArgs *self, LoomWvBool *isRedirected);
    LoomWvHresult (__stdcall *get_RequestHeaders)(LoomWvICoreWebView2NavigationStartingEventArgs *self, LoomWvICoreWebView2HttpRequestHeaders **requestHeaders);
    LoomWvHresult (__stdcall *get_Cancel)(LoomWvICoreWebView2NavigationStartingEventArgs *self, LoomWvBool *cancel);
    LoomWvHresult (__stdcall *put_Cancel)(LoomWvICoreWebView2NavigationStartingEventArgs *self, LoomWvBool cancel);
    LoomWvHresult (__stdcall *get_NavigationId)(LoomWvICoreWebView2NavigationStartingEventArgs *self, LoomWvUint64 *navigationId);
};

/* ICoreWebView2NewWindowRequestedEventArgs  IID=34acb11c-fc37-4418-9132-f9c21d1eafb9  base=IUnknown */
struct LoomWvICoreWebView2NewWindowRequestedEventArgs {
    const LoomWvICoreWebView2NewWindowRequestedEventArgsVtbl *lpVtbl;
};
struct LoomWvICoreWebView2NewWindowRequestedEventArgsVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_Uri)(LoomWvICoreWebView2NewWindowRequestedEventArgs *self, wchar_t **uri);
    LoomWvHresult (__stdcall *put_NewWindow)(LoomWvICoreWebView2NewWindowRequestedEventArgs *self, LoomWvICoreWebView2 *newWindow);
    LoomWvHresult (__stdcall *get_NewWindow)(LoomWvICoreWebView2NewWindowRequestedEventArgs *self, LoomWvICoreWebView2 **newWindow);
    LoomWvHresult (__stdcall *put_Handled)(LoomWvICoreWebView2NewWindowRequestedEventArgs *self, LoomWvBool handled);
    LoomWvHresult (__stdcall *get_Handled)(LoomWvICoreWebView2NewWindowRequestedEventArgs *self, LoomWvBool *handled);
    LoomWvHresult (__stdcall *get_IsUserInitiated)(LoomWvICoreWebView2NewWindowRequestedEventArgs *self, LoomWvBool *isUserInitiated);
    LoomWvHresult (__stdcall *GetDeferral)(LoomWvICoreWebView2NewWindowRequestedEventArgs *self, LoomWvICoreWebView2Deferral **deferral);
    LoomWvHresult (__stdcall *get_WindowFeatures)(LoomWvICoreWebView2NewWindowRequestedEventArgs *self, LoomWvICoreWebView2WindowFeatures **value);
};

/* ICoreWebView2WebMessageReceivedEventArgs  IID=0f99a40c-e962-4207-9e92-e3d542eff849  base=IUnknown */
struct LoomWvICoreWebView2WebMessageReceivedEventArgs {
    const LoomWvICoreWebView2WebMessageReceivedEventArgsVtbl *lpVtbl;
};
struct LoomWvICoreWebView2WebMessageReceivedEventArgsVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_Source)(LoomWvICoreWebView2WebMessageReceivedEventArgs *self, wchar_t **value);
    LoomWvHresult (__stdcall *get_WebMessageAsJson)(LoomWvICoreWebView2WebMessageReceivedEventArgs *self, wchar_t **value);
    LoomWvHresult (__stdcall *TryGetWebMessageAsString)(LoomWvICoreWebView2WebMessageReceivedEventArgs *self, wchar_t **value);
};

/* ICoreWebView2NavigationCompletedEventArgs  IID=30d68b7d-20d9-4752-a9ca-ec8448fbb5c1  base=IUnknown */
struct LoomWvICoreWebView2NavigationCompletedEventArgs {
    const LoomWvICoreWebView2NavigationCompletedEventArgsVtbl *lpVtbl;
};
struct LoomWvICoreWebView2NavigationCompletedEventArgsVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *get_IsSuccess)(LoomWvICoreWebView2NavigationCompletedEventArgs *self, LoomWvBool *isSuccess);
    LoomWvHresult (__stdcall *get_WebErrorStatus)(LoomWvICoreWebView2NavigationCompletedEventArgs *self, int *webErrorStatus);
    LoomWvHresult (__stdcall *get_NavigationId)(LoomWvICoreWebView2NavigationCompletedEventArgs *self, LoomWvUint64 *navigationId);
};

/* ICoreWebView2WebResourceRequestedEventHandler  IID=ab00b74c-15f1-4646-80e8-e76341d25d71  base=IUnknown */
struct LoomWvICoreWebView2WebResourceRequestedEventHandler {
    const LoomWvICoreWebView2WebResourceRequestedEventHandlerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2WebResourceRequestedEventHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(LoomWvICoreWebView2WebResourceRequestedEventHandler *self, LoomWvICoreWebView2 *sender, LoomWvICoreWebView2WebResourceRequestedEventArgs *args);
};

/* ICoreWebView2NavigationStartingEventHandler  IID=9adbe429-f36d-432b-9ddc-f8881fbd76e3  base=IUnknown */
struct LoomWvICoreWebView2NavigationStartingEventHandler {
    const LoomWvICoreWebView2NavigationStartingEventHandlerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2NavigationStartingEventHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(LoomWvICoreWebView2NavigationStartingEventHandler *self, LoomWvICoreWebView2 *sender, LoomWvICoreWebView2NavigationStartingEventArgs *args);
};

/* ICoreWebView2NewWindowRequestedEventHandler  IID=d4c185fe-c81c-4989-97af-2d3fa7ab5651  base=IUnknown */
struct LoomWvICoreWebView2NewWindowRequestedEventHandler {
    const LoomWvICoreWebView2NewWindowRequestedEventHandlerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2NewWindowRequestedEventHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(LoomWvICoreWebView2NewWindowRequestedEventHandler *self, LoomWvICoreWebView2 *sender, LoomWvICoreWebView2NewWindowRequestedEventArgs *args);
};

/* ICoreWebView2WebMessageReceivedEventHandler  IID=57213f19-00e6-49fa-8e07-898ea01ecbd2  base=IUnknown */
struct LoomWvICoreWebView2WebMessageReceivedEventHandler {
    const LoomWvICoreWebView2WebMessageReceivedEventHandlerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2WebMessageReceivedEventHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(LoomWvICoreWebView2WebMessageReceivedEventHandler *self, LoomWvICoreWebView2 *sender, LoomWvICoreWebView2WebMessageReceivedEventArgs *args);
};

/* ICoreWebView2NavigationCompletedEventHandler  IID=d33a35bf-1c49-4f98-93ab-006e0533fe1c  base=IUnknown */
struct LoomWvICoreWebView2NavigationCompletedEventHandler {
    const LoomWvICoreWebView2NavigationCompletedEventHandlerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2NavigationCompletedEventHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(LoomWvICoreWebView2NavigationCompletedEventHandler *self, LoomWvICoreWebView2 *sender, LoomWvICoreWebView2NavigationCompletedEventArgs *args);
};

/* ICoreWebView2DocumentTitleChangedEventHandler  IID=f5f2b923-953e-4042-9f95-f3a118e1afd4  base=IUnknown */
struct LoomWvICoreWebView2DocumentTitleChangedEventHandler {
    const LoomWvICoreWebView2DocumentTitleChangedEventHandlerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2DocumentTitleChangedEventHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(LoomWvICoreWebView2DocumentTitleChangedEventHandler *self, LoomWvICoreWebView2 *sender, LoomWvIUnknown *args);
};

/* ICoreWebView2WindowCloseRequestedEventHandler  IID=5c19e9e0-092f-486b-affa-ca8231913039  base=IUnknown */
struct LoomWvICoreWebView2WindowCloseRequestedEventHandler {
    const LoomWvICoreWebView2WindowCloseRequestedEventHandlerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2WindowCloseRequestedEventHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(LoomWvICoreWebView2WindowCloseRequestedEventHandler *self, LoomWvICoreWebView2 *sender, LoomWvIUnknown *args);
};

/* ICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler  IID=b99369f3-9b11-47b5-bc6f-8e7895fcea17  base=IUnknown */
struct LoomWvICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler {
    const LoomWvICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandlerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(LoomWvICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler *self, LoomWvHresult errorCode, const wchar_t *result);
};

/* ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler  IID=4e8a3389-c9d8-4bd2-b6b5-124fee6cc14d  base=IUnknown */
struct LoomWvICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler {
    const LoomWvICoreWebView2CreateCoreWebView2EnvironmentCompletedHandlerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2CreateCoreWebView2EnvironmentCompletedHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(LoomWvICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler *self, LoomWvHresult errorCode, LoomWvICoreWebView2Environment *result);
};

/* ICoreWebView2CreateCoreWebView2ControllerCompletedHandler  IID=6c4819f3-c9b7-4260-8127-c9f5bde7f68c  base=IUnknown */
struct LoomWvICoreWebView2CreateCoreWebView2ControllerCompletedHandler {
    const LoomWvICoreWebView2CreateCoreWebView2ControllerCompletedHandlerVtbl *lpVtbl;
};
struct LoomWvICoreWebView2CreateCoreWebView2ControllerCompletedHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(LoomWvICoreWebView2CreateCoreWebView2ControllerCompletedHandler *self, LoomWvHresult errorCode, LoomWvICoreWebView2Controller *result);
};


#ifdef __cplusplus
}
#endif

#endif /* LOOM_WEBVIEW2_C_ABI_H */
