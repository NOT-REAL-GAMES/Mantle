//! Read-only geometry/effect calls, independent of the page VM's frame pump.
use super::*;

fn relative_type() -> Type {
    Type::Record(
        ["height", "left", "top", "width", "x", "y"]
            .map(|s| (s.into(), Type::Number))
            .into(),
    )
}
pub(super) fn signatures() -> Vec<HostSignature> {
    [
        ("ui.vrel", vec![Type::Number, Type::Number, Type::String]),
        ("ui.drel", vec![Type::Number, Type::Number]),
        (
            "ui.erel",
            vec![Type::Number, Type::Number, Type::Number, Type::String],
        ),
    ]
    .into_iter()
    .map(|(name, params)| HostSignature {
        name: name.into(),
        params,
        result: relative_type(),
        is_async: false,
    })
    .collect()
}
pub(super) fn query_host(
    document: &Document,
    viewport: [f32; 4],
    name: &str,
    args: &[HostValue],
) -> Result<HostValue, String> {
    let (space, target, node, x, y) = match (name, args) {
        (
            "ui.vrel",
            [
                HostValue::Number(x),
                HostValue::Number(y),
                HostValue::String(target),
            ],
        ) => ("vrel", target.as_str(), 0, *x, *y),
        ("ui.drel", [HostValue::Number(x), HostValue::Number(y)]) => ("drel", "", 0, *x, *y),
        (
            "ui.erel",
            [
                HostValue::Number(node),
                HostValue::Number(x),
                HostValue::Number(y),
                HostValue::String(target),
            ],
        ) => ("erel", target.as_str(), DocumentHost::node(*node)?, *x, *y),
        _ => return Err("invalid relative query arguments".into()),
    };
    let value = document.relative_geometry(space, target, node, [x as f32, y as f32], viewport)?;
    let value = serde_json::to_value(value).map_err(|e| e.to_string())?;
    let fields = ["height", "left", "top", "width", "x", "y"]
        .into_iter()
        .map(|key| {
            Ok((
                key.into(),
                HostValue::Number(
                    value[key]
                        .as_f64()
                        .ok_or("invalid relative geometry result")?,
                ),
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(HostValue::Record(fields))
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MantlePoint {
    pub x: f32,
    pub y: f32,
}
/// Begin one bounded paint evaluation batch and update the current viewport.
/// # Safety
/// Handle must be live and exclusively accessible on its owner thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_spatial_begin(
    handle: *mut c_void,
    viewport: MantleGpuRect,
    seconds: f64,
) -> *mut c_char {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return string(json!({"error":"invalid native handle"}));
    };
    if [viewport.x, viewport.y, viewport.width, viewport.height]
        .iter()
        .any(|v| !v.is_finite() || v.abs() > 10_000_000.0)
        || viewport.width <= 0.0
        || viewport.height <= 0.0
        || !seconds.is_finite()
        || seconds < 0.0
    {
        return string(json!({"error":"invalid spatial viewport or clock"}));
    }
    // A pending layout still needs the newest scroll origin before a page
    // geometry query executes in the queued frame.
    browser
        .viewport
        .set([viewport.x, viewport.y, viewport.width, viewport.height]);
    if browser.dirty.get() || browser.dimensions != (viewport.width, viewport.height) {
        return string(json!({"pending_layout":true}));
    }
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        let rect = [viewport.x, viewport.y, viewport.width, viewport.height];
        if rect
            .iter()
            .any(|n| !n.is_finite() || n.abs() > 10_000_000.0)
            || viewport.width <= 0.0
            || viewport.height <= 0.0
        {
            return Err("invalid relative viewport".into());
        }
        let doc = browser.document.as_ref().ok_or("no active document")?;
        if browser.dirty.get() {
            return Err("relative geometry requires a current layout".into());
        }
        doc.borrow().begin_spatial_frame_at(seconds)?;
        browser.viewport.set(rect);
        Ok(())
    }));
    match outcome {
        Ok(Ok(())) => string(json!({"ok":true})),
        Ok(Err(error)) => string(json!({"error":error})),
        Err(_) => string(json!({"error":"spatial frame processing failed"})),
    }
}

/// Register an explicit document-local viewport, invalidating the old layout.
/// # Safety
/// Handle is exclusive and name is valid NUL-terminated UTF-8 for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_relative_viewport(
    handle: *mut c_void,
    name: *const c_char,
    bounds: MantleGpuRect,
) -> *mut c_char {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return string(json!({"error":"invalid native handle"}));
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        browser
            .document
            .as_ref()
            .ok_or("no active document")?
            .borrow_mut()
            .set_viewport_reference(
                unsafe { input(name)? },
                [bounds.x, bounds.y, bounds.width, bounds.height],
            )?;
        browser.dirty.set(true);
        Ok(())
    }));
    match outcome {
        Ok(Ok(())) => string(json!({"ok":true})),
        Ok(Err(error)) => string(json!({"error":error})),
        Err(_) => string(json!({"error":"viewport registration failed"})),
    }
}
/// # Safety
/// Handle must be live and exclusive on its owner thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_spatial_statistics(handle: *mut c_void) -> *mut c_char {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return string(json!({"error":"invalid native handle"}));
    };
    match &browser.document {
        Some(document) => string(json!(document.borrow().spatial_statistics())),
        None => string(json!({})),
    }
}
/// Returns copied JSON weights for document-space reference cluster positions.
/// No layout or page VM execution occurs in this call.
/// # Safety
/// Handle is exclusive; points references `count` live points for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_spatial_weights(
    handle: *mut c_void,
    node: u64,
    points: *const MantlePoint,
    count: usize,
) -> *mut c_char {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return string(json!({"error":"invalid native handle"}));
    };
    if count > 4096 || (count > 0 && points.is_null()) {
        return string(json!({"error":"invalid or excessive spatial samples"}));
    }
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<f32>, String> {
        if browser.dirty.get() {
            return Err("relative geometry requires a current layout".into());
        }
        let samples: Vec<_> = if count == 0 {
            vec![]
        } else {
            unsafe { std::slice::from_raw_parts(points, count) }
                .iter()
                .map(|p| [p.x, p.y])
                .collect()
        };
        browser
            .document
            .as_ref()
            .ok_or("no active document")?
            .borrow_mut()
            .sample_font_weights(node, &samples, browser.viewport.get())
    }));
    match outcome {
        Ok(Ok(weights)) => string(json!({"weights":weights})),
        Ok(Err(error)) => string(json!({"error":error})),
        Err(_) => string(json!({"error":"spatial sampling failed"})),
    }
}
/// Query finalized bounds and normalized position in the requested reference.
/// # Safety
/// Handle exclusive and strings valid NUL-terminated UTF-8 for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_relative_query(
    handle: *mut c_void,
    space: *const c_char,
    target: *const c_char,
    node: u64,
    point: MantlePoint,
) -> *mut c_char {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return string(json!({"error":"invalid native handle"}));
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<Json, String> {
        if browser.dirty.get() {
            return Err("relative geometry requires a current layout".into());
        }
        let value = browser
            .document
            .as_ref()
            .ok_or("no active document")?
            .borrow()
            .relative_geometry(
                unsafe { input(space)? },
                unsafe { input(target)? },
                node,
                [point.x, point.y],
                browser.viewport.get(),
            )?;
        Ok(json!({"value":value}))
    }));
    match outcome {
        Ok(Ok(value)) => string(value),
        Ok(Err(error)) => string(json!({"error":error})),
        Err(_) => string(json!({"error":"relative query failed"})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn layout(browser: &mut Browser) -> Json {
        browser
            .frame(400.0, 200.0, &mut |text, size, _, width| {
                (
                    (text.chars().count() as f32 * size * 0.5).min(width),
                    size * 1.2,
                )
            })
            .unwrap()
    }
    #[test]
    fn page_relative_hosts_read_finalized_geometry_and_reject_dirty_queries() {
        let mut browser = Browser::new();
        browser
            .open(
                "mantle://fixture/relative",
                "<div id='box' style='width:200px;height:100px'>Value</div>",
            )
            .unwrap();
        browser.script("let b=ui.find('box'); let e=ui.erel(b,100,50); let v=ui.vrel(100,50); let d=ui.drel(100,50); ui.setText(b,text.number(e.width + v.width + d.width));").unwrap();
        let result = layout(&mut browser);
        assert_eq!(result["runtime_state"], "finished");
        assert!(
            result["scene"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["text"] == "1000")
        );
        let mut browser = Browser::new();
        browser
            .open("mantle://fixture/relative", "<div id='box'>Value</div>")
            .unwrap();
        browser
            .script("let b=ui.find('box'); ui.setText(b,'changed'); let e=ui.erel(b,0,0);")
            .unwrap();
        let result = layout(&mut browser);
        assert_eq!(result["runtime_state"], "error");
        assert!(result["diagnostics"].to_string().contains("stale"));
    }
    #[test]
    fn geometry_and_spatial_calls_do_not_pump_document_vm_or_layout() {
        let mut browser = Browser::new();
        browser.open("mantle://fixture/relative", "<!doctype html><p id='box' style='width:200px;height:100px;font-weight:calc({return 200 + 600 * erel().x;})'>Weights</p>").unwrap();
        let first = layout(&mut browser);
        assert!(
            first["scene"]["diagnostics"].as_array().unwrap().is_empty(),
            "{first}"
        );
        let document = browser.document.as_ref().unwrap().borrow();
        let node = document.find("box").unwrap();
        let bounds = document
            .relative_geometry("erel", "", node, [0.0, 0.0], [0.0, 0.0, 400.0, 200.0])
            .unwrap();
        let points = [
            [bounds.left as f32, bounds.top as f32],
            [(bounds.left + bounds.width) as f32, bounds.top as f32],
        ];
        document.begin_spatial_frame();
        assert_eq!(
            document
                .sample_font_weights(node, &points, [0.0, 0.0, 400.0, 200.0])
                .unwrap(),
            vec![200.0, 800.0]
        );
        let scrolled = document
            .relative_geometry("vrel", "", node, [100.0, 150.0], [0.0, 100.0, 400.0, 200.0])
            .unwrap();
        assert_eq!(scrolled.y, 0.25);
        drop(document);
        assert!(browser.vm.is_none());
        assert!(!browser.dirty.get());
        assert!(layout(&mut browser)["scene"].is_null());
    }
    unsafe fn json_string(pointer: *mut c_char) -> Json {
        let value =
            serde_json::from_str(unsafe { CStr::from_ptr(pointer) }.to_str().unwrap()).unwrap();
        unsafe { mantle_string_free(pointer) };
        value
    }
    #[test]
    fn trusted_spatial_abi_validates_batches_and_navigation_lifetime() {
        let mut browser = Box::new(Browser::new());
        browser
            .open("mantle://fixture/relative", "<p id='box'>Weights</p>")
            .unwrap();
        layout(&mut browser);
        let node = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("box")
            .unwrap();
        let handle = (&mut *browser as *mut Browser).cast();
        let viewport = MantleGpuRect {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 200.0,
        };
        unsafe {
            assert_eq!(
                json_string(mantle_spatial_begin(handle, viewport, 0.0))["ok"],
                true
            );
            assert!(
                json_string(mantle_spatial_weights(handle, node, std::ptr::null(), 4097))["error"]
                    .is_string()
            );
            let point = MantlePoint { x: 0.0, y: 0.0 };
            assert_eq!(
                json_string(mantle_spatial_weights(handle, node, &point, 1))["weights"][0],
                400.0
            );
            assert!(
                json_string(mantle_relative_query(
                    handle,
                    c"vrel".as_ptr(),
                    c"unrelated-window".as_ptr(),
                    node,
                    point
                ))["error"]
                    .is_string()
            );
            browser.event(node, "input", "edited", "").ok();
            browser.dirty.set(true);
            assert_eq!(
                json_string(mantle_spatial_begin(handle, viewport, 0.0))["pending_layout"],
                true
            );
            layout(&mut browser);
            assert_eq!(
                json_string(mantle_spatial_begin(handle, viewport, 0.0))["ok"],
                true
            );
            let resized = MantleGpuRect {
                width: 450.0,
                ..viewport
            };
            assert_eq!(
                json_string(mantle_spatial_begin(handle, resized, 0.0))["pending_layout"],
                true
            );
            assert!(
                json_string(mantle_spatial_begin(
                    handle,
                    MantleGpuRect {
                        width: f32::NAN,
                        ..viewport
                    },
                    0.0
                ))["error"]
                    .is_string()
            );
            assert_eq!(
                json_string(mantle_relative_viewport(
                    handle,
                    c"panel".as_ptr(),
                    viewport
                ))["ok"],
                true
            );
            assert_eq!(
                json_string(mantle_spatial_begin(handle, viewport, 0.0))["pending_layout"],
                true
            );
            layout(&mut browser);
            assert!(
                json_string(mantle_relative_query(
                    handle,
                    c"vrel".as_ptr(),
                    c"panel".as_ptr(),
                    node,
                    point
                ))["value"]
                    .is_object()
            );
            browser.abandon();
            assert!(
                json_string(mantle_spatial_weights(handle, node, &point, 1))["error"].is_string()
            );
        }
    }
}
