//! A shared screen in a window of its own. There is no page in it: GTK draws the pictures as they come.
use std::cell::RefCell;

use gtk::{DrawingArea, Window, WindowType, cairo::Context, gdk::prelude::GdkContextExt, gdk_pixbuf::{Pixbuf, PixbufLoader, prelude::*}, glib::{MainContext, Propagation}, prelude::*};
use tokio::sync::oneshot;

/// As what LiveKit's side knows it, like the places in the page.
pub const ID: &str = "apart";

struct Apart {
    who: String,
    window: Window,
    area: DrawingArea,
    picture: Option<Pixbuf>,
}

thread_local! {
    /// One at a time, on the thread of the app's windows.
    static OPEN: RefCell<Option<Apart>> = const { RefCell::new(None) };
}

/// Opens it for someone's screen, or closes it if that is in it already. `sized` hears how many pixels it has, and
/// None once it is gone.
pub fn toggle(who: &str, sized: impl Fn(Option<(u32, u32)>) + Clone + 'static) {
    let before = OPEN.take();
    let same = before.as_ref().is_some_and(|before| before.who == who);
    if let Some(before) = before {
        before.window.close();
    }
    if same {
        return;
    }
    let (window, area) = (Window::new(WindowType::Toplevel), DrawingArea::new());
    window.set_title("Shared screen · Purrlor");
    window.set_default_size(960, 540);
    window.add(&area);
    area.connect_draw(|area, on| {
        OPEN.with_borrow(|open| draw(on, (area.allocated_width(), area.allocated_height()), open.as_ref().and_then(|open| open.picture.as_ref())));
        Propagation::Stop
    });
    area.connect_size_allocate({
        let sized = sized.clone();
        move |area, place| {
            let pixels = |side: i32| u32::try_from(side * area.scale_factor()).unwrap_or_default();
            sized(Some((pixels(place.width()), pixels(place.height()))));
        }
    });
    window.connect_destroy(move |window| {
        // Another one may have taken its place.
        if OPEN.with_borrow(|open| open.as_ref().is_none_or(|open| open.window == *window)) {
            OPEN.set(None);
            sized(None);
        }
    });
    OPEN.set(Some(Apart { who: who.to_owned(), window: window.clone(), area, picture: None }));
    window.show_all();
}

/// They stopped sharing, or the call is over. From any thread.
pub fn close() {
    MainContext::default().invoke(|| {
        let window = OPEN.with_borrow(|open| open.as_ref().map(|open| open.window.clone()));
        if let Some(window) = window {
            window.close();
        }
    });
}

/// Shows the next picture, a JPEG, and waits until it is there: a slow computer gets fewer, not old ones.
pub async fn show(jpeg: Vec<u8>) {
    let (done, shown) = oneshot::channel::<()>();
    MainContext::default().invoke(move || {
        let picture = opened(&jpeg);
        OPEN.with_borrow_mut(|open| if let (Some(open), Some(picture)) = (open, picture) {
            open.picture = Some(picture);
            open.area.queue_draw();
        });
        let _ = done.send(());
    });
    let _ = shown.await;
}

fn opened(jpeg: &[u8]) -> Option<Pixbuf> {
    let loader = PixbufLoader::with_type("jpeg").ok()?;
    loader.write(jpeg).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

/// Where a picture goes in a window: all of it, in the middle. How much larger it is, and where it begins.
fn fit((wide, high): (i32, i32), (across, down): (i32, i32)) -> (f64, f64, f64) {
    let [wide, high, across, down] = [wide, high, across, down].map(|side| f64::from(side.max(1)));
    let scale = (across / wide).min(down / high);
    (scale, (across - wide * scale) / 2.0, (down - high * scale) / 2.0)
}

fn draw(on: &Context, place: (i32, i32), picture: Option<&Pixbuf>) {
    on.set_source_rgb(0.0, 0.0, 0.0);
    let _ = on.paint();
    let Some(picture) = picture else { return };
    let (scale, left, top) = fit((picture.width(), picture.height()), place);
    on.translate(left, top);
    on.scale(scale, scale);
    on.set_source_pixbuf(picture, 0.0, 0.0);
    let _ = on.paint();
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use gtk::cairo::{Format, ImageSurface};

    /// `broadwayd :7 & GDK_BACKEND=broadway BROADWAY_DISPLAY=:7 cargo test -p purrlor-app --features desktop -- --ignored window`
    #[test]
    #[ignore = "needs a screen, such as broadwayd's"]
    fn a_window_shows_what_comes_and_goes_when_it_ends() {
        gtk::init().unwrap();
        let (said, heard) = std::sync::mpsc::channel();
        toggle("mochi", move |size| { let _ = said.send(size); });
        let picture = Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, 320, 180).unwrap();
        picture.fill(0xff00_00ff);
        let jpeg = picture.save_to_bufferv("jpeg", &[]).unwrap();
        let other = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(show(jpeg));
            std::thread::sleep(std::time::Duration::from_millis(500));
            close();
        });
        let mut shown = false;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < until && !(shown && OPEN.with_borrow(Option::is_none)) {
            while gtk::events_pending() {
                gtk::main_iteration();
            }
            shown |= OPEN.with_borrow(|open| open.as_ref().is_some_and(|open| open.picture.as_ref().is_some_and(|picture| picture.width() == 320)));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        other.join().unwrap();
        let sizes: Vec<_> = heard.try_iter().collect();
        assert!(shown && OPEN.with_borrow(Option::is_none), "{sizes:?}");
        assert!(sizes.contains(&Some((960, 540))) && sizes.last() == Some(&None), "{sizes:?}");
    }

    #[test]
    fn a_picture_is_whole_and_in_the_middle() {
        assert_eq!(fit((1280, 720), (640, 480)), (0.5, 0.0, 60.0));
        assert_eq!(fit((100, 100), (400, 200)), (2.0, 100.0, 0.0));
        // Drawn without any screen.
        let white = Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, 100, 100).unwrap();
        white.fill(0xffff_ffff);
        let mut surface = ImageSurface::create(Format::Rgb24, 400, 200).unwrap();
        draw(&Context::new(&surface).unwrap(), (400, 200), Some(&white));
        surface.flush();
        let (across, all) = (surface.stride() as usize, surface.data().unwrap());
        assert_eq!([50, 200, 350].map(|x| all[100 * across + x * 4]), [0, 255, 0]);
    }
}
