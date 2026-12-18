package tensorast

// Point represents a zero-based (row, column) byte offset position in source text.
type Point struct {
	Row    uint32
	Column uint32
}

// Range represents a half-open byte and point span [StartByte, EndByte) in source text.
type Range struct {
	StartByte  uint32
	EndByte    uint32
	StartPoint Point
	EndPoint   Point
}

// InputEdit describes a single byte/point edit applied to a source buffer
// before calling [Tree.Edit] and [Tree.Reparse] or [Parser.Parse].
type InputEdit struct {
	StartByte   uint32
	OldEndByte  uint32
	NewEndByte  uint32
	StartPoint  Point
	OldEndPoint Point
	NewEndPoint Point
}
