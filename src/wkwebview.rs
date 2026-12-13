
use std::sync::LazyLock;
use std::os::raw::c_void;
use std::ffi::{CString, CStr};
use std::collections::HashMap;
use std::sync::Mutex;
use objc::runtime::{Class, Object, Sel, Method, Imp};
use objc::{msg_send, sel, sel_impl};
use block::Block;
use crate::opts::{LOGIN_URL, REGISTER_URL};

static OG_IMPS: LazyLock<Mutex<HashMap<usize, Imp>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static mut OG_SET_NAV: Option<extern "C" fn(*mut Object, Sel, *mut Object)> = None;

/// Dismiss the modal presentation containing the callback WKWebView.
unsafe fn dismiss_webview_presentation(webview: *mut Object) {
    if webview.is_null() {
        return;
    }

    // The window is a more reliable route to the presenting controller than
    // relying only on WKWebView's responder chain.
    let window: *mut Object = msg_send![webview, window];
    if window.is_null() {
        return;
    }

    let root: *mut Object = msg_send![window, rootViewController];
    if root.is_null() {
        return;
    }

    // Find the top-most presented controller. Login web views are commonly
    // presented inside a navigation/controller wrapper.
    let mut top = root;
    loop {
        let presented: *mut Object = msg_send![top, presentedViewController];
        if presented.is_null() {
            break;
        }
        top = presented;
    }

    // Dismissing from the root controller closes its presented modal stack.
    let has_presentation: bool = {
        let presented: *mut Object = msg_send![root, presentedViewController];
        !presented.is_null()
    };

    if has_presentation {
        let _: () = msg_send![
            root,
            dismissViewControllerAnimated: true
            completion: std::ptr::null_mut::<Object>()
        ];
        return;
    }

    // Fallback: if the app attached the web view to a child controller
    // without a root-level modal, find its owning controller via responders.
    let view_controller_cls = match Class::get("UIViewController") {
        Some(cls) => cls,
        None => return,
    };

    let mut responder: *mut Object = webview;
    while !responder.is_null() {
        let is_controller: bool =
            msg_send![responder, isKindOfClass: view_controller_cls];
        if is_controller {
            let presenting: *mut Object =
                msg_send![responder, presentingViewController];
            if !presenting.is_null() {
                let _: () = msg_send![
                    responder,
                    dismissViewControllerAnimated: true
                    completion: std::ptr::null_mut::<Object>()
                ];
                return;
            }
        }
        responder = msg_send![responder, nextResponder];
    }
}

#[unsafe(link_section = "__TEXT,__text")]
unsafe extern "C" fn decide_policy_hook(
    this: *mut Object,
    _cmd: Sel,
    webview: *mut Object,
    navigation_action: *mut Object,
    decision_handler: *mut c_void,
) {
    let delegate_cls: *const Class = msg_send![this, class];
    let og_imp = {
        OG_IMPS.lock().unwrap().get(&(delegate_cls as usize)).copied()
    };

    let call_og = || {
        if let Some(imp) = og_imp {
            let f: extern "C" fn(
                *mut Object, Sel, *mut Object, *mut Object, *mut c_void
            ) = unsafe { std::mem::transmute(imp) };
            f(this, _cmd, webview, navigation_action, decision_handler);
        }
    };

    if navigation_action.is_null() {
        call_og();
        return;
    }

    let target_frame: *mut Object =
        unsafe { msg_send![navigation_action, targetFrame] };

    let is_main_frame: bool = if target_frame.is_null() {
        true
    } else {
        unsafe { msg_send![target_frame, isMainFrame] }
    };

    if !is_main_frame {
        if !decision_handler.is_null() {
            let block: &Block<(i64,), ()> =
                unsafe { &*(decision_handler as *mut Block<(i64,), ()>) };
            unsafe { block.call((1,)) };
        }
        return;
    }

    let request: *mut Object = unsafe {
        msg_send![navigation_action, request]
    };

    if request.is_null() {
        call_og();
        return;
    }

    let url_obj: *mut Object = unsafe {
        msg_send![request, URL]
    };

    if url_obj.is_null() {
        call_og();
        return;
    }

    let scheme: *mut Object = unsafe {
        msg_send![url_obj, scheme]
    };

    if !scheme.is_null() {
        let scheme_cstr: *const i8 =
            unsafe { msg_send![scheme, UTF8String] };

        if !scheme_cstr.is_null() {
            let scheme_str = unsafe {
                CStr::from_ptr(scheme_cstr).to_string_lossy()
            };

            let host: *mut Object =
                unsafe { msg_send![url_obj, host] };

            let host_str = if !host.is_null() {
                let c: *const i8 =
                    unsafe { msg_send![host, UTF8String] };

                if !c.is_null() {
                    Some(unsafe {
                        CStr::from_ptr(c).to_string_lossy().to_string()
                    })
                } else {
                    None
                }
            } else {
                None
            };

            // Preserve Fortnite's original authorization handling.
            if scheme_str == "com.epicgames.fortnite"
                && host_str.as_deref() == Some("authorize")
            {
                call_og();
                return;
            }

            // Better Reload successful-login callback.
            // Stop the callback from loading inside the WKWebView, then
            // dismiss the controller presenting the login web view.
            if scheme_str == "betterreload"
                && host_str.as_deref() == Some("login")
            {
                if !decision_handler.is_null() {
                    let block: &Block<(i64,), ()> =
                        unsafe {
                            &*(decision_handler as *mut Block<(i64,), ()>)
                        };
                    unsafe { block.call((0,)) };
                }

                unsafe {
                    dismiss_webview_presentation(webview);
                }
                return;
            }

            // Preserve existing handling for other custom URL schemes.
            if scheme_str != "http" && scheme_str != "https" {
                if !decision_handler.is_null() {
                    let block: &Block<(i64,), ()> =
                        unsafe {
                            &*(decision_handler as *mut Block<(i64,), ()>)
                        };
                    unsafe { block.call((0,)) };
                }

                let ui_app: *mut Object = unsafe {
                    msg_send![
                        Class::get("UIApplication").unwrap(),
                        sharedApplication
                    ]
                };

                let can: bool = unsafe {
                    msg_send![ui_app, canOpenURL: url_obj]
                };

                if can {
                    let _: () = unsafe {
                        msg_send![
                            ui_app,
                            openURL: url_obj
                            options: std::ptr::null::<Object>()
                            completionHandler: std::ptr::null::<Object>()
                        ]
                    };
                }

                return;
            }
        }
    }

    let abs: *mut Object = unsafe {
        msg_send![url_obj, absoluteString]
    };

    if abs.is_null() {
        call_og();
        return;
    }

    let cstr: *const i8 =
        unsafe { msg_send![abs, UTF8String] };

    if cstr.is_null() {
        call_og();
        return;
    }

    let url_str = match unsafe { CStr::from_ptr(cstr).to_str() } {
        Ok(s) => s,
        Err(_) => {
            call_og();
            return;
        }
    };

    let redirect_to = if url_str.contains("/id/login") {
        Some(LOGIN_URL)
    } else if url_str.contains("/id/register") {
        Some(REGISTER_URL)
    } else {
        None
    };

    if let Some(target) = redirect_to {
        if !decision_handler.is_null() {
            let block: &Block<(i64,), ()> =
                unsafe { &*(decision_handler as *mut Block<(i64,), ()>) };
            unsafe { block.call((1,)) };
        }

        unsafe {
            let ns_str_cls = Class::get("NSString").unwrap();
            let ns_url_cls = Class::get("NSURL").unwrap();
            let req_cls = Class::get("NSURLRequest").unwrap();

            let cstr = CString::new(target).unwrap();
            let ns_str: *mut Object =
                msg_send![ns_str_cls, stringWithUTF8String: cstr.as_ptr()];
            let url: *mut Object =
                msg_send![ns_url_cls, URLWithString: ns_str];
            let req: *mut Object =
                msg_send![req_cls, requestWithURL: url];

            let _: () = msg_send![webview, loadRequest: req];
        }

        return;
    }

    if !decision_handler.is_null() {
        let block: &Block<(i64,), ()> =
            unsafe { &*(decision_handler as *mut Block<(i64,), ()>) };
        unsafe { block.call((1,)) };
    }
}

unsafe extern "C" fn set_navigation_delegate_hook(
    this: *mut Object,
    _cmd: Sel,
    delegate: *mut Object,
) {
    if !delegate.is_null() {
        let delegate_cls: *const Class =
            unsafe { msg_send![delegate, class] };

        let key = delegate_cls as usize;
        let mut map = OG_IMPS.lock().unwrap();

        if !map.contains_key(&key) {
            let sel = sel!(webView:decidePolicyForNavigationAction:decisionHandler:);

            let method = unsafe {
                objc::runtime::class_getInstanceMethod(delegate_cls, sel)
            } as *mut Method;

            if !method.is_null() {
                let og_imp =
                    unsafe { objc::runtime::method_getImplementation(method) };

                map.insert(key, og_imp);

                let new_imp: Imp = unsafe {
                    std::mem::transmute(
                        decide_policy_hook as unsafe extern "C" fn(
                            *mut Object,
                            Sel,
                            *mut Object,
                            *mut Object,
                            *mut c_void,
                        )
                    )
                };

                unsafe {
                    objc::runtime::method_setImplementation(method, new_imp);
                }
            }
        }
    }

    if let Some(og) = unsafe { OG_SET_NAV } {
        og(this, _cmd, delegate);
    }
}

pub unsafe fn init_moonwave_webview_delegate() {
    let cls = Class::get("WKWebView").unwrap();
    let sel = sel!(setNavigationDelegate:);

    let method = unsafe {
        objc::runtime::class_getInstanceMethod(cls, sel)
    } as *mut Method;

    if method.is_null() {
        return;
    }

    unsafe {
        OG_SET_NAV = Some(std::mem::transmute(
            objc::runtime::method_getImplementation(method)
        ));
    }

    let new_imp: Imp = unsafe {
        std::mem::transmute(
            set_navigation_delegate_hook as unsafe extern "C" fn(
                *mut Object,
                Sel,
                *mut Object,
            )
        )
    };

    unsafe {
        objc::runtime::method_setImplementation(method, new_imp);
    }
}
