class virtual shape name =
  object (self)
    val name : string = name
    method name = name
    method virtual area : float
    method describe = Printf.sprintf "%s with area %.2f" self#name self#area
  end

class circle r =
  object
    inherit shape "circle"
    val mutable radius = r
    method area = Float.pi *. radius *. radius
    method grow k = radius <- radius *. k
  end

class square side =
  object
    inherit shape "square" as super
    method area = side *. side
    method! describe = "[" ^ super#describe ^ "]"
  end

class counter = object
  val mutable n = 0
  method incr = n <- n + 1; n
  method reset = n <- 0
end

let shapes : shape list = [ (new circle 1.0 :> shape); (new square 2.0 :> shape) ]

let point = object
  val x = 3
  val y = 4
  method norm = sqrt (float_of_int (x * x + y * y))
end

let () =
  List.iter (fun s -> print_endline s#describe) shapes;
  let c = new counter in
  ignore c#incr;
  Printf.printf "%d %.1f\n" c#incr point#norm;
  let ci = new circle 0.5 in
  ci#grow 2.0;
  print_endline ci#describe
