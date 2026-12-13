mod archive;
pub(crate) mod image;
mod viewer;

pub fn run() -> eframe::Result {
    viewer::run()
}
