defmodule Broken.Paren do
  def call(list) do
    Enum.map(list, fn x -> x * 2 end
    |> Enum.sum()
  end

  def other do
    IO.puts("still here"
  end
end
