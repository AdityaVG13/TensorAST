type t
type 'a box = Box of 'a
type ('k, 'v) table
type color = Red | Green | Blue
type shape =
  | Circle of float
  | Rect of { width : float; height : float }
type point = { x : float; y : float; mutable label : string }
type abstract_alias = int list
