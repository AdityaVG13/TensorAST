use super::{Context, LineBoundary, Position, Reader, Result, StackOp, read_mode};
use crate::langfile::IdentityHasher;

const LINE_BOUNDARY: u16 = 1 << 6;

#[cfg(feature = "compiler")]
pub(super) fn write(w: &mut super::Writer, context: Context, boundary: Option<&LineBoundary>) {
    w.u8(context.position.wire());
    w.u8(context.stack.wire());
    w.u16(
        u16::from(context.separator)
            | u16::from(context.terminator) << 1
            | u16::from(context.unconditional) << 2
            | u16::from(context.pending_heredoc == Some(true)) << 3
            | u16::from(context.pending_heredoc == Some(false)) << 4
            | u16::from(context.recovery_from_caller) << 5
            | (u16::from(boundary.is_some()) * LINE_BOUNDARY),
    );
    if let Some(boundary) = boundary {
        w.u16(boundary.tab);
        w.bytes(&boundary.comment);
    }
}

pub(super) fn read(r: &mut Reader<'_>) -> Result<(Context, Option<LineBoundary>)> {
    let position = read_mode(r, Position::from_wire, "invalid scanner context")?;
    let stack = read_mode(r, StackOp::from_wire, "invalid scanner context")?;
    r.check(
        !matches!(stack, StackOp::LayoutPush | StackOp::LayoutPop),
        "invalid scanner context",
    )?;
    let flags = r.u16()?;
    r.check(
        flags & !(32 | LINE_BOUNDARY) < 24,
        "invalid scanner context",
    )?;
    let boundary = if flags & LINE_BOUNDARY == 0 {
        None
    } else {
        let tab = r.u16()?;
        let comment = r.bytes()?;
        r.check(
            tab > 0 && !comment.iter().any(|byte| matches!(byte, b'\r' | b'\n')),
            "invalid indentation guard",
        )?;
        Some(LineBoundary {
            tab,
            comment: comment.into(),
        })
    };
    Ok((
        Context {
            position,
            stack,
            separator: flags & 1 != 0,
            terminator: flags & 2 != 0,
            unconditional: flags & 4 != 0,
            pending_heredoc: (flags & 0x18 != 0).then_some(flags & 8 != 0),
            recovery_from_caller: flags & 32 != 0,
        },
        boundary,
    ))
}

pub(super) fn feed_identity(
    h: &mut IdentityHasher,
    context: Context,
    boundary: Option<&LineBoundary>,
) {
    h.byte(
        context.position as u8
            | u8::from(context.separator) << 7
            | u8::from(context.terminator) << 6
            | u8::from(context.recovery_from_caller) << 5,
    );
    h.byte((context.stack as i8).to_ne_bytes()[0]);
    if let Some(pending) = context.pending_heredoc {
        h.byte(0xa5);
        h.flag(pending);
    }
    if let Some(boundary) = boundary {
        h.byte(0xa6);
        h.u16le(boundary.tab);
        h.blob(&boundary.comment);
    }
}
