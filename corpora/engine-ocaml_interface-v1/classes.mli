class counter : int -> object
  val mutable count : int
  method incr : unit
  method get : int
end

class type printable = object
  method print : Format.formatter -> unit
end

class virtual shape : object
  method virtual area : float
  method describe : string
end
