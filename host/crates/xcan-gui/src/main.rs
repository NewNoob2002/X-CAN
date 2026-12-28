//! X-CAN desktop GUI built with GPUI and gpui-component (implemented in M6c).

fn main() {
    let _ = xcan_core::transport::usb_ids::VID;
    let _ = gpui::px(0.0);
    let _ = std::any::type_name::<gpui_component::Theme>();
    println!("xcan-gui placeholder (M6c)");
}
