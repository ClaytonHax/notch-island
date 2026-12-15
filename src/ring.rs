//! A tiny circular usage gauge (the "lil wheel").

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;

pub struct RingIvars { pct: Cell<f64>, spin: Cell<f64> }

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DIUsageRing"]
    #[ivars = RingIvars]
    pub struct UsageRing;

    unsafe impl NSObjectProtocol for UsageRing {}

    impl UsageRing {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let b = self.bounds();
            let lw = (b.size.width * 0.16).max(2.0);
            let r = b.size.width.min(b.size.height) / 2.0 - lw / 2.0 - 0.5;
            let c = NSPoint::new(b.size.width / 2.0, b.size.height / 2.0);
            let pct = self.ivars().pct.get();
            let spin = self.ivars().spin.get();
            unsafe {
                // track
                let track = NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                    NSPoint::new(c.x - r, c.y - r), NSSize::new(2.0 * r, 2.0 * r)));
                track.setLineWidth(lw);
                NSColor::colorWithWhite_alpha(1.0, 0.18).setStroke();
                track.stroke();

                if spin >= 0.0 {
                    // working: a rotating arc
                    let arc = NSBezierPath::bezierPath();
                    let start = 90.0 - spin;
                    arc.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(c, r, start, start - 100.0, true);
                    arc.setLineWidth(lw);
                    arc.setLineCapStyle(NSLineCapStyle::Round);
                    NSColor::colorWithSRGBRed_green_blue_alpha(0.851, 0.467, 0.341, 1.0).setStroke();
                    arc.stroke();
                } else if pct > 0.0 {
                    let arc = NSBezierPath::bezierPath();
                    let sweep = 360.0 * pct.clamp(0.0, 1.0);
                    arc.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(c, r, 90.0, 90.0 - sweep, true);
                    arc.setLineWidth(lw);
                    arc.setLineCapStyle(NSLineCapStyle::Round);
                    let col = if pct >= 0.9 { NSColor::systemRedColor() }
                              else if pct >= 0.7 { NSColor::systemOrangeColor() }
                              else { NSColor::colorWithSRGBRed_green_blue_alpha(0.851, 0.467, 0.341, 1.0) };
                    col.setStroke();
                    arc.stroke();
                }
            }
        }
    }
);

impl UsageRing {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RingIvars { pct: Cell::new(-1.0), spin: Cell::new(-1.0) });
        unsafe { msg_send![super(this), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(18.0, 18.0))] }
    }
    /// 0..1 usage; negative = unknown.
    pub fn set_pct(&self, p: f64) {
        if (self.ivars().pct.get() - p).abs() > 0.0005 { self.ivars().pct.set(p); unsafe { self.setNeedsDisplay(true); } }
    }
    /// Angle in degrees for the "working" spinner; negative turns the spinner off.
    pub fn set_spin(&self, deg: f64) {
        if (self.ivars().spin.get() - deg).abs() > 0.01 { self.ivars().spin.set(deg); unsafe { self.setNeedsDisplay(true); } }
    }
}
