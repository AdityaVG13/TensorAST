defmodule Numbers do
  @moduledoc ~S"""
  Number utilities. Use `fib/1` like:

      Numbers.fib(10) #=> 55
  """

  def fib(0), do: 0
  def fib(1), do: 1
  def fib(n) when n > 1, do: fib(n - 1) + fib(n - 2)

  def sum([]), do: 0
  def sum([h | t]), do: h + sum(t)

  def tail_sum(list, acc \\ 0)
  def tail_sum([], acc), do: acc
  def tail_sum([h | t], acc), do: tail_sum(t, acc + h)

  def primes do
    Stream.iterate(2, &(&1 + 1))
    |> Stream.filter(&prime?/1)
  end

  defp prime?(n) when n < 4, do: n > 1

  defp prime?(n) do
    limit = n |> :math.sqrt() |> trunc()
    Enum.all?(2..limit, fn d -> rem(n, d) != 0 end)
  end

  def numbers do
    [1_000_000, 0x1F, 0o17, 0b1010, 3.14, 1.0e-10, ?a, ?\n, -42]
  end

  def chunked(list) do
    list
    |> Enum.chunk_every(3, 2, :discard)
    |> Enum.with_index(1)
    |> Enum.into(%{}, fn {chunk, i} -> {i, chunk} end)
  end
end
