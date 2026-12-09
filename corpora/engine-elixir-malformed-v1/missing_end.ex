defmodule Broken.End do
  def first(x) do
    if x > 0 do
      :pos
    else
      :neg
  end

  def second(y) do
    case y do
      1 -> :one
      _ -> :other
    end
  end
