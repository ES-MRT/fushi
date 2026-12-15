//! Finder's device page, General part (docs/ios-devices.md): the device's name, model, capacity and battery, and its
//! iOS version. Get Info on a device's root opens it; Fushi changes nothing on the device from here.

use bk::platform::WindowControls;
use bk::prelude::*;
use torin::prelude::Gaps;

use crate::format;
use crate::idevice;
use crate::localize::tr;

/// The value a device page opens with: the device's UDID.
#[derive(Clone, Debug, PartialEq)]
pub struct DevicePage(pub String);

#[derive(PartialEq)]
pub struct DevicePageWindow(pub String);

// Finder's header glyph, in points.
const GLYPH: f32 = 64.0;

impl Component for DevicePageWindow {
    fn render(&self) -> impl IntoElement {
        let phones = crate::live::use_phones(true);
        let phone = phones
            .read()
            .iter()
            .find(|phone| phone.udid == self.0)
            .cloned();
        // Finder titles the page with the device's name.
        let (controls, udid) = (WindowControls::get(), self.0.clone());
        use_side_effect(move || {
            if let Some(phone) = phones.read().iter().find(|phone| phone.udid == udid) {
                controls.set_title(phone.name.clone());
            }
        });
        let Some(phone) = phone else {
            return bk::views::feedback::ContentUnavailableView::new(
                tr!("device-disconnected", name = tr!("ios-device")).to_owned(),
                Symbol::ExclamationMarkTriangle,
            )
            .into_element();
        };
        let model = idevice::model_name(&phone.model);
        let mut summary = vec![model.clone()];
        if let Some((total, _)) = phone.capacity {
            summary.push(format::byte_count(total));
        }
        if let Some(battery) = phone.battery {
            summary.push(tr!("device-battery", level = battery).to_owned());
        }
        let row = |label: String, value: String| {
            HStack::new()
                .spacing(8.0)
                .child(Text::new(label).font(SUBHEADLINE).width(Size::px(90.0)))
                .child(Text::new(value).font(SUBHEADLINE))
        };
        let capacity = phone.capacity.map(|(total, free)| {
            let used = total.saturating_sub(free) as f32 / total.max(1) as f32;
            VStack::new()
                .spacing(6.0)
                .cross_align(Alignment::Start)
                .child(row(
                    tr!("device-capacity").to_owned(),
                    tr!(
                        "device-available",
                        available = format::byte_count(free),
                        total = format::byte_count(total)
                    )
                    .to_owned(),
                ))
                .child(bk::indicator::CapacityIndicator::new(
                    tr!("device-capacity"),
                    used,
                ))
        });
        VStack::new()
            .spacing(14.0)
            .cross_align(Alignment::Start)
            .padding(Gaps::new(24.0, 24.0, 24.0, 24.0))
            .child(
                HStack::new()
                    .spacing(16.0)
                    .child(Image::system(Symbol::Iphone).size(GLYPH))
                    .child(
                        VStack::new()
                            .spacing(4.0)
                            .cross_align(Alignment::Start)
                            .child(Text::new(phone.name.clone()).font(TITLE_3))
                            .child(Text::new(summary.join(" · ")).font(FOOTNOTE)),
                    ),
            )
            .child(Divider::new())
            .child(row(
                tr!("device-software").to_owned(),
                tr!("device-version", version = phone.version.as_str()).to_owned(),
            ))
            .maybe_child(capacity)
            .into_element()
    }
}
