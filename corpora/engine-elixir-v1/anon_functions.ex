defmodule Funs do
  def basics do
    add = fn a, b -> a + b end
    square = &(&1 * &1)
    upcase = &String.upcase/1
    multi = fn
      0 -> :zero
      n when n > 0 -> :pos
      _ -> :neg
    end

    {add.(1, 2), square.(4), upcase.("x"), multi.(-3)}
  end

  def captures do
    Enum.map([1, 2, 3], &to_string/1)
    Enum.reduce([1, 2, 3], 0, &+/2)
    Enum.map([{1, 2}], &{elem(&1, 1), elem(&1, 0)})
    Enum.map(["a"], &"#{&1}!")
    &Kernel.is_atom/1
  end

  def closures(x) do
    counter = fn -> x + 1 end
    nested = fn y -> fn z -> x + y + z end end
    nested.(1).(2) + counter.()
  end

  def operators(a, b) do
    [
      a + b, a - b, a * b, a / b,
      a == b, a != b, a === b, a !== b,
      a < b, a > b, a <= b, a >= b,
      a and b, a or b, not a,
      a && b, a || b, !a,
      a <> b, a ++ b, a -- b,
      a in b, a not in b,
      a |> b, a =~ b,
      -a, +b, ^a
    ]
  end

  def unary_args(x) do
    abs -x
  end
end
