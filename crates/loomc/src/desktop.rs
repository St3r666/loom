//! M5.4 desktop builtins (`desktop_start`, `DesktopApp`, `DesktopConfig`,
//! `RpcRequest`, `RpcResponse`), `--runtime` selection, and `E0605` checks.
use crate::ast::{Builtin, Diagnostic, FieldDecl, Program, Span, StructDecl, Type};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopRuntime {
    Webview2,
    HeadlessRpc,
}

impl DesktopRuntime {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "webview2" => Ok(DesktopRuntime::Webview2),
            "headless-rpc" => Ok(DesktopRuntime::HeadlessRpc),
            other => Err(format!(
                "invalid --runtime value '{}': expected 'webview2' or 'headless-rpc'",
                other
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DesktopRuntimes {
    pub webview2: bool,
    pub headless_rpc: bool,
}

impl DesktopRuntimes {
    pub fn add(&mut self, runtime: DesktopRuntime) {
        match runtime {
            DesktopRuntime::Webview2 => self.webview2 = true,
            DesktopRuntime::HeadlessRpc => self.headless_rpc = true,
        }
    }

    pub fn any(&self) -> bool {
        self.webview2 || self.headless_rpc
    }
}

pub fn is_desktop_type(name: &str) -> bool {
    matches!(
        name,
        "DesktopConfig" | "RpcRequest" | "RpcResponse" | "DesktopApp"
    )
}

pub fn is_desktop_key(key: &str) -> bool {
    matches!(
        key,
        "desktop_start"
            | "DesktopApp.next_request"
            | "DesktopApp.reply"
            | "DesktopApp.close"
    )
}

fn field(name: &str, ty: Type) -> FieldDecl {
    FieldDecl {
        name: name.into(),
        ty,
        span: Span { line: 1, col: 1 },
    }
}

fn decl(name: &str, fields: Vec<FieldDecl>, builtin: Option<Builtin>) -> StructDecl {
    StructDecl {
        name: name.into(),
        generics: vec![],
        variants: vec![],
        fields,
        span: Span { line: 1, col: 1 },
        builtin,
        is_pub: true,
        module: usize::MAX,
        file: String::new(),
    }
}

pub fn desktop_struct_decls() -> Vec<StructDecl> {
    let json = Type::Struct("JsonValue".into());
    vec![
        decl(
            "DesktopConfig",
            vec![
                field("title", Type::String),
                field("asset_root", Type::String),
                field("entry", Type::String),
                field("width", Type::Int),
                field("height", Type::Int),
                field("devtools_port", Type::Int),
                field("headless_rpc", Type::Bool),
                field("rpc_timeout_ms", Type::Int),
            ],
            None,
        ),
        decl(
            "RpcRequest",
            vec![
                field("id", Type::Int),
                field("method", Type::String),
                field("params", json.clone()),
            ],
            None,
        ),
        decl(
            "RpcResponse",
            vec![
                field("id", Type::Int),
                field("ok", Type::Bool),
                field("result", json),
                field("error", Type::String),
            ],
            None,
        ),
        decl("DesktopApp", vec![], Some(Builtin::DesktopApp)),
    ]
}

pub fn unsupported_target_diag(runtimes: &DesktopRuntimes, file: &str) -> Option<Diagnostic> {
    if runtimes.webview2 && !cfg!(windows) {
        return Some(Diagnostic::new(
            "E0605",
            "--runtime webview2 is only supported on Windows hosts",
            file,
            Span { line: 1, col: 1 },
        ));
    }
    None
}

pub fn missing_runtime_diag(program: &Program, runtimes: &DesktopRuntimes) -> Option<Diagnostic> {
    if runtimes.any() {
        return None;
    }
    let used = program.desktop_use.as_ref()?;
    Some(Diagnostic::new(
        "E0605",
        format!(
            "desktop builtin '{}' requires --runtime webview2 or --runtime headless-rpc",
            used.builtin
        ),
        &used.file,
        used.span,
    ))
}

const START_BODY: &str = r#"    LoomDesktopConfig c_cfg;
    LoomDesktopApp *handle = NULL;
    const char *err;
    $RET r;
    memset(&c_cfg, 0, sizeof(c_cfg));
    memset(&r, 0, sizeof(r));
    c_cfg.title = loom_p_a0.f_title.ptr != NULL ? loom_p_a0.f_title.ptr : "";
    c_cfg.asset_root = loom_p_a0.f_asset_root.ptr != NULL ? loom_p_a0.f_asset_root.ptr : "";
    c_cfg.entry = loom_p_a0.f_entry.ptr != NULL ? loom_p_a0.f_entry.ptr : "";
    c_cfg.width = loom_p_a0.f_width;
    c_cfg.height = loom_p_a0.f_height;
    c_cfg.devtools_port = loom_p_a0.f_devtools_port;
    c_cfg.headless_rpc = loom_p_a0.f_headless_rpc ? 1 : 0;
    c_cfg.rpc_timeout_ms = loom_p_a0.f_rpc_timeout_ms;
    err = loom_desktop_start(&c_cfg, &handle);
    loom_string_drop(&loom_p_a0.f_title);
    loom_string_drop(&loom_p_a0.f_asset_root);
    loom_string_drop(&loom_p_a0.f_entry);
    if (err == NULL && handle != NULL) {
        loom_s_DesktopApp app;
        memset(&app, 0, sizeof(app));
        app.f_handle = handle;
        app.id = loom_trace_alloc(1);
        r.f_tag = 1;
        r.f_data.v1.p0 = app;
        return r;
    }
    if (handle != NULL) {
        loom_desktop_drop(handle);
    }
    {
        const char *emsg = err != NULL ? err : "desktop startup failed";
        r.f_tag = 2;
        r.f_data.v2.p0 = loom_string_new(emsg, (int64_t)strlen(emsg));
    }
    return r;
"#;

const NEXT_BODY: &str = r#"    LoomDesktopRequest creq;
    LoomJsonValue parsed;
    const char *perr = NULL;
    bool parsed_ok = false;
    $RET r;
    memset(&r, 0, sizeof(r));
    memset(&creq, 0, sizeof(creq));
    if (!loom_desktop_next_request(loom_p_a0->f_handle, &creq)) {
        r.f_tag = 2;
        return r;
    }
    memset(&parsed, 0, sizeof(parsed));
    if (creq.params != NULL && creq.params[0] != '\0') {
        loom_string ptxt = loom_string_new(creq.params, (int64_t)strlen(creq.params));
        parsed_ok = loom_json_parse(&ptxt, &parsed, &perr);
        loom_string_drop(&ptxt);
    }
    (void)perr;
    {
        loom_s_RpcRequest req;
        memset(&req, 0, sizeof(req));
        req.f_id = creq.id;
        if (creq.method != NULL) {
            req.f_method = loom_string_new(creq.method, (int64_t)strlen(creq.method));
        } else {
            req.f_method = loom_string_new("", 0);
        }
        if (parsed_ok) {
            req.f_params = parsed;
        } else {
            loom_json_value_drop(&parsed);
            memset(&req.f_params, 0, sizeof(req.f_params));
            req.f_params.f_tag = 1;
        }
        loom_desktop_free_buf(creq.method);
        loom_desktop_free_buf(creq.params);
        r.f_tag = 1;
        r.f_data.v1.p0 = req;
        return r;
    }
"#;

const REPLY_BODY: &str = r#"    int ok = loom_p_a1.f_ok ? 1 : 0;
    loom_string payload;
    memset(&payload, 0, sizeof(payload));
    if (ok) {
        payload = loom_json_stringify(&loom_p_a1.f_result);
    }
    (void)loom_desktop_reply(
        loom_p_a0->f_handle,
        loom_p_a1.f_id,
        ok,
        ok ? (payload.ptr != NULL ? payload.ptr : "")
           : (loom_p_a1.f_error.ptr != NULL ? loom_p_a1.f_error.ptr : ""));
    if (ok) {
        loom_string_drop(&payload);
    }
    loom_json_value_drop(&loom_p_a1.f_result);
    loom_string_drop(&loom_p_a1.f_error);
"#;

const CLOSE_BODY: &str = r#"    loom_desktop_close(loom_p_a0->f_handle);
"#;

pub fn emit_desktop_wrapper(key: &str, ret: &str, out: &mut String) -> bool {
    let body = match key {
        "desktop_start" => START_BODY,
        "DesktopApp.next_request" => NEXT_BODY,
        "DesktopApp.reply" => REPLY_BODY,
        "DesktopApp.close" => CLOSE_BODY,
        _ => return false,
    };
    out.push_str(&body.replace("$RET", ret));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_flag_parsing() {
        assert_eq!(
            DesktopRuntime::parse("webview2").ok(),
            Some(DesktopRuntime::Webview2)
        );
        assert_eq!(
            DesktopRuntime::parse("headless-rpc").ok(),
            Some(DesktopRuntime::HeadlessRpc)
        );
        assert!(DesktopRuntime::parse("headless").is_err());
        assert!(DesktopRuntime::parse("").is_err());
        let mut r = DesktopRuntimes::default();
        assert!(!r.any());
        r.add(DesktopRuntime::Webview2);
        r.add(DesktopRuntime::HeadlessRpc);
        assert!(r.webview2 && r.headless_rpc);
    }

    #[test]
    fn desktop_struct_decls_cover_api() {
        let decls = desktop_struct_decls();
        let names: Vec<&str> = decls.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["DesktopConfig", "RpcRequest", "RpcResponse", "DesktopApp"]
        );
        let cfg = &decls[0];
        let fields: Vec<&str> = cfg.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            fields,
            vec![
                "title",
                "asset_root",
                "entry",
                "width",
                "height",
                "devtools_port",
                "headless_rpc",
                "rpc_timeout_ms"
            ]
        );
        assert!(matches!(decls[3].builtin, Some(Builtin::DesktopApp)));
        for d in &decls {
            assert!(d.is_pub);
            assert!(is_desktop_type(&d.name));
        }
    }

    #[test]
    fn desktop_wrappers_emit_expected_calls() {
        let mut c = String::new();
        assert!(emit_desktop_wrapper("desktop_start", "loom_s_Res", &mut c));
        assert!(c.contains("loom_desktop_start(&c_cfg, &handle)"));
        assert!(c.contains("loom_string_drop(&loom_p_a0.f_title)"));
        assert!(c.contains("loom_trace_alloc(1)"));
        c.clear();
        assert!(emit_desktop_wrapper("DesktopApp.next_request", "loom_s_Opt", &mut c));
        assert!(c.contains("loom_desktop_next_request"));
        assert!(c.contains("loom_json_parse"));
        assert!(c.contains("loom_desktop_free_buf(creq.method)"));
        assert!(c.contains("loom_desktop_free_buf(creq.params)"));
        c.clear();
        assert!(emit_desktop_wrapper("DesktopApp.reply", "void", &mut c));
        assert!(c.contains("loom_json_stringify(&loom_p_a1.f_result)"));
        assert!(c.contains("loom_desktop_reply"));
        assert!(c.contains("loom_json_value_drop(&loom_p_a1.f_result)"));
        assert!(c.contains("loom_string_drop(&loom_p_a1.f_error)"));
        c.clear();
        assert!(emit_desktop_wrapper("DesktopApp.close", "void", &mut c));
        assert!(c.contains("loom_desktop_close"));
        assert!(!emit_desktop_wrapper("json_parse", "void", &mut c));
    }
}
