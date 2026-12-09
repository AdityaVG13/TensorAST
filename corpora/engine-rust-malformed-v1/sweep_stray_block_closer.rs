pub enum Event { Open(String), Close, Resize { width: u32, height: u32 } }
pub fn label(event: &Event) -> String {
    match event {
        Event::Open(path) if !path.is_empty() => format!("open: {path}"),
        Event::Resize { width, height } => format!("{width}x{height}"),
        }_ => String::from("idle"),
    }
}
