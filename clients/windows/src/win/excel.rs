//! Which cell is active in Excel, through Excel's own object model: the
//! screen and UI Automation can lag behind an arrow key.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPPARAMS, IDispatch};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::AccessibleObjectFromWindow;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GA_ROOT, GetAncestor, OBJID_NATIVEOM};
use windows::core::{BSTR, GUID, HSTRING, Interface, PCWSTR, w};

/// English names, whatever the language of Excel.
const ENGLISH: u32 = 0x0409;

/// The sheet window of the Excel window `window` is in; None: not Excel.
pub fn sheet_window(window: HWND) -> Option<HWND> {
    // SAFETY: plain window reads.
    unsafe {
        let desk = FindWindowExW(Some(GetAncestor(window, GA_ROOT)), None, w!("XLDESK"), None).ok()?;
        FindWindowExW(Some(desk), None, w!("EXCEL7"), None).ok()
    }
}

/// `[Book1]Sheet1!$A$1`: names one cell among the workbooks of that Excel.
/// Excel refuses while a cell is being edited: an error, never a guess.
pub fn active_cell(sheet: isize) -> windows::core::Result<String> {
    let mut window: Option<IDispatch> = None;
    // SAFETY: COM is initialized on this thread; fills one interface pointer.
    unsafe {
        AccessibleObjectFromWindow(
            super::probe::hwnd(sheet),
            OBJID_NATIVEOM.0 as u32,
            &IDispatch::IID,
            (&raw mut window).cast(),
        )?;
    }
    let window = window.ok_or_else(windows::core::Error::empty)?;
    let cell = IDispatch::try_from(&get(&window, "ActiveCell", &mut [])?)?;
    // RowAbsolute, ColumnAbsolute, ReferenceStyle (A1), External: last first.
    let mut style = [true.into(), 1i32.into(), true.into(), true.into()];
    let address = BSTR::try_from(&get(&cell, "Address", &mut style)?)?;
    if address.is_empty() {
        return Err(windows::core::Error::empty());
    }
    Ok(address.to_string())
}

fn get(object: &IDispatch, name: &str, args: &mut [VARIANT]) -> windows::core::Result<VARIANT> {
    let name = HSTRING::from(name);
    let mut id = 0;
    let mut value = VARIANT::default();
    let params = DISPPARAMS {
        rgvarg: args.as_mut_ptr(),
        cArgs: args.len() as u32,
        ..Default::default()
    };
    // SAFETY: the name, arguments and result outlive both calls.
    unsafe {
        object.GetIDsOfNames(&GUID::zeroed(), &PCWSTR(name.as_ptr()), 1, ENGLISH, &mut id)?;
        object.Invoke(
            id,
            &GUID::zeroed(),
            ENGLISH,
            DISPATCH_FLAGS(DISPATCH_PROPERTYGET.0 | DISPATCH_METHOD.0),
            &params,
            Some(&mut value),
            None,
            None,
        )?;
    }
    Ok(value)
}
