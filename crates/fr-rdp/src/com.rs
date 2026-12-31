//! 装 ActiveX 控件要的那几样：最小的一个容器（[`Site`]）、收它报的事的（[`Sink`]）、按名字给设定的
//! （[`Late`]）、按位置调接口表的（[`Raw`]）。

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::Variant::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{
    BOOL, BSTR, Error, GUID, HRESULT, HSTRING, IUnknown, Interface, OutRef, PCWSTR, Ref, Result,
    implement, interface,
};
use windows_core::IUnknownImpl as _;

// ---------- 给设定 ----------

/// 按名字给、按名字叫（`IDispatch`）。
pub(crate) struct Late(IDispatch);

impl Late {
    pub(crate) fn of(from: &IUnknown) -> Result<Late> {
        Ok(Late(from.cast()?))
    }

    fn invoke(&self, name: &str, flags: DISPATCH_FLAGS, args: &mut [VARIANT]) -> Result<VARIANT> {
        let named = |err: Error| Error::new(err.code(), format!("{name}: {}", err.message()));
        let wide = HSTRING::from(name);
        let mut id = 0;
        unsafe { (self.0).GetIDsOfNames(&GUID::zeroed(), &PCWSTR(wide.as_ptr()), 1, 0, &mut id) }
            .map_err(named)?;
        let mut put = DISPID_PROPERTYPUT;
        let setting = flags == DISPATCH_PROPERTYPUT;
        let params = DISPPARAMS {
            rgvarg: args.as_mut_ptr(),
            rgdispidNamedArgs: match setting {
                true => &mut put,
                false => std::ptr::null_mut(),
            },
            cArgs: args.len() as u32,
            cNamedArgs: u32::from(setting),
        };
        let mut out = VARIANT::default();
        unsafe {
            let out = Some(&raw mut out);
            (self.0).Invoke(id, &GUID::zeroed(), 0, flags, &params, out, None, None)
        }
        .map_err(named)?;
        Ok(out)
    }

    pub(crate) fn put(&self, name: &str, value: impl Into<VARIANT>) -> Result<()> {
        let value = &mut [value.into()];
        self.invoke(name, DISPATCH_PROPERTYPUT, value).map(drop)
    }

    pub(crate) fn get(&self, name: &str) -> Result<VARIANT> {
        self.invoke(name, DISPATCH_PROPERTYGET, &mut [])
    }

    pub(crate) fn number(&self, name: &str) -> i32 {
        let value = self.get(name).ok();
        value
            .and_then(|value| i32::try_from(&value).ok())
            .unwrap_or_default()
    }

    pub(crate) fn call(
        &self,
        name: &str,
        args: impl IntoIterator<Item = VARIANT>,
    ) -> Result<VARIANT> {
        // 参数倒着放
        let mut args: Vec<VARIANT> = args.into_iter().collect();
        args.reverse();
        self.invoke(name, DISPATCH_METHOD, &mut args)
    }

    /// 下面的一组设定。
    pub(crate) fn part(&self, name: &str) -> Result<Late> {
        Ok(Late(IDispatch::try_from(&self.get(name)?)?))
    }
}

/// 名字里叫不到的，按接口表里的位置叫。
pub(crate) struct Raw(IUnknown);

impl Raw {
    pub(crate) fn of(from: &IUnknown, iid: &GUID) -> Result<Raw> {
        let mut found = std::ptr::null_mut();
        // SAFETY: 查到的就是一个 COM 接口，引用数已经替这里加过
        unsafe {
            from.query(iid, &mut found).ok()?;
            Ok(Raw(IUnknown::from_raw(found)))
        }
    }

    /// 接口表第 `at` 格（从 `QueryInterface` 数起）。
    ///
    /// # Safety
    /// `F` 要和那一格的函数一样。
    unsafe fn slot<F: Copy>(&self, at: usize) -> F {
        const { assert!(size_of::<F>() == size_of::<*const c_void>()) };
        unsafe {
            let table = *(self.0.as_raw() as *const *const *const c_void);
            std::mem::transmute_copy(&*table.add(at))
        }
    }

    /// 第 `at` 格是 `put_X(VARIANT_BOOL)`。
    pub(crate) fn put_bool(&self, at: usize, value: bool) -> Result<()> {
        type Put = unsafe extern "system" fn(*mut c_void, VARIANT_BOOL) -> HRESULT;
        // SAFETY: 见 `control.rs` 里各格的出处
        unsafe { self.slot::<Put>(at)(self.0.as_raw(), value.into()) }.ok()
    }

    /// 第 `at` 格是 `put_X(BSTR)`。
    pub(crate) fn put_text(&self, at: usize, text: &str) -> Result<()> {
        type Put = unsafe extern "system" fn(*mut c_void, ManuallyDrop<BSTR>) -> HRESULT;
        let text = BSTR::from(text);
        // SAFETY: 同 `put_bool`；字借给它用，用完由这里放掉
        unsafe {
            let borrowed: ManuallyDrop<BSTR> = std::mem::transmute_copy(&text);
            self.slot::<Put>(at)(self.0.as_raw(), borrowed)
        }
        .ok()
    }

    /// `IMsRdpExtendedSettings::put_Property`
    pub(crate) fn put_property(&self, name: &str, value: impl Into<VARIANT>) -> Result<()> {
        type Put =
            unsafe extern "system" fn(*mut c_void, ManuallyDrop<BSTR>, *const VARIANT) -> HRESULT;
        let (name, value) = (BSTR::from(name), value.into());
        // SAFETY: 名字借给它用，用完由这里放掉
        unsafe {
            let borrowed: ManuallyDrop<BSTR> = std::mem::transmute_copy(&name);
            self.slot::<Put>(3)(self.0.as_raw(), borrowed, &value)
        }
        .ok()
    }
}

// ---------- 容器 ----------

/// 控件装在窗口 `window` 里，占满它。
#[implement(IOleClientSite, IOleInPlaceSite, IOleInPlaceFrame, IOleControlSite)]
pub(crate) struct Site {
    pub(crate) window: HWND,
    /// 控件里面有了焦点
    pub(crate) focused: Rc<dyn Fn()>,
}

impl IOleClientSite_Impl for Site_Impl {
    fn SaveObject(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetMoniker(&self, _: &OLEGETMONIKER, _: &OLEWHICHMK) -> Result<IMoniker> {
        Err(E_NOTIMPL.into())
    }
    fn GetContainer(&self) -> Result<IOleContainer> {
        Err(E_NOINTERFACE.into())
    }
    fn ShowObject(&self) -> Result<()> {
        Ok(())
    }
    fn OnShowWindow(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn RequestNewObjectLayout(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IOleWindow_Impl for Site_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.window)
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IOleInPlaceSite_Impl for Site_Impl {
    fn CanInPlaceActivate(&self) -> Result<()> {
        Ok(())
    }
    fn OnInPlaceActivate(&self) -> Result<()> {
        Ok(())
    }
    fn OnUIActivate(&self) -> Result<()> {
        (self.focused)();
        Ok(())
    }
    fn GetWindowContext(
        &self,
        frame: OutRef<IOleInPlaceFrame>,
        document: OutRef<IOleInPlaceUIWindow>,
        place: *mut RECT,
        clip: *mut RECT,
        info: *mut OLEINPLACEFRAMEINFO,
    ) -> Result<()> {
        frame.write(Some(self.to_interface()))?;
        document.write(None)?;
        let mut area = RECT::default();
        // SAFETY: 几个指针是控件给来填的
        unsafe {
            GetClientRect(self.window, &mut area)?;
            place.write(area);
            clip.write(area);
            if let Some(info) = info.as_mut() {
                info.fMDIApp = false.into();
                info.hwndFrame = self.window;
                info.haccel = HACCEL::default();
                info.cAccelEntries = 0;
            }
        }
        Ok(())
    }
    fn Scroll(&self, _: &SIZE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn OnUIDeactivate(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn OnInPlaceDeactivate(&self) -> Result<()> {
        Ok(())
    }
    fn DiscardUndoState(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn DeactivateAndUndo(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn OnPosRectChange(&self, _: *const RECT) -> Result<()> {
        Ok(())
    }
}

impl IOleInPlaceUIWindow_Impl for Site_Impl {
    fn GetBorder(&self) -> Result<RECT> {
        Err(INPLACE_E_NOTOOLSPACE.into())
    }
    fn RequestBorderSpace(&self, _: *const RECT) -> Result<()> {
        Err(INPLACE_E_NOTOOLSPACE.into())
    }
    fn SetBorderSpace(&self, _: *const RECT) -> Result<()> {
        Ok(())
    }
    fn SetActiveObject(&self, _: Ref<IOleInPlaceActiveObject>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
}

impl IOleInPlaceFrame_Impl for Site_Impl {
    fn InsertMenus(&self, _: HMENU, _: *mut OLEMENUGROUPWIDTHS) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetMenu(&self, _: HMENU, _: isize, _: HWND) -> Result<()> {
        Ok(())
    }
    fn RemoveMenus(&self, _: HMENU) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetStatusText(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn EnableModeless(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn TranslateAccelerator(&self, _: *const MSG, _: u16) -> Result<()> {
        Err(S_FALSE.into())
    }
}

impl IOleControlSite_Impl for Site_Impl {
    fn OnControlInfoChanged(&self) -> Result<()> {
        Ok(())
    }
    fn LockInPlaceActive(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn GetExtendedControl(&self) -> Result<IDispatch> {
        Err(E_NOTIMPL.into())
    }
    fn TransformCoords(&self, _: *mut POINTL, _: *mut POINTF, _: &XFORMCOORDS) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn TranslateAccelerator(&self, _: *const MSG, _: KEYMODIFIERS) -> Result<()> {
        Err(S_FALSE.into())
    }
    fn OnFocus(&self, got: BOOL) -> Result<()> {
        if got.as_bool() {
            (self.focused)();
        }
        Ok(())
    }
    fn ShowPropertyFrame(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

// ---------- 听事 ----------

/// 控件报事用的接口，只有 `IDispatch` 那几个方法。
#[interface("336d5562-efa8-482e-8cb3-c5c0fc7a7db6")]
pub(crate) unsafe trait IMsTscAxEvents: IDispatch {}

/// 报一件事：编号（`IMsTscAxEvents` 的 dispid）和它的参数，参数不是整数的是 0。
pub(crate) type Heard = Rc<dyn Fn(i32, &[i32])>;

#[implement(IMsTscAxEvents)]
pub(crate) struct Sink {
    pub(crate) heard: Heard,
}

impl IMsTscAxEvents_Impl for Sink_Impl {}

impl IDispatch_Impl for Sink_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }
    fn GetIDsOfNames(
        &self,
        _: *const GUID,
        _: *const PCWSTR,
        _: u32,
        _: u32,
        _: *mut i32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Invoke(
        &self,
        id: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        params: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> Result<()> {
        // SAFETY: 控件给的参数，个数写在里面
        let args = unsafe { params.as_ref() }
            .filter(|params| !params.rgvarg.is_null())
            .map(|params| unsafe {
                std::slice::from_raw_parts(params.rgvarg, params.cArgs as usize)
            })
            .unwrap_or_default();
        // 倒着放的
        let numbers = args.iter().rev();
        let numbers: Vec<i32> = numbers
            .map(|arg| i32::try_from(arg).unwrap_or_default())
            .collect();
        (self.heard)(id, &numbers);
        Ok(())
    }
}
