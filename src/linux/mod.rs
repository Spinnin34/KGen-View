mod archive;
pub(crate) mod image;
mod pdf;
mod viewer;

pub fn run() -> eframe::Result {
    viewer::run()
}
