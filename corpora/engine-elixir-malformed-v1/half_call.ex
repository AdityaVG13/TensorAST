defmodule Broken.Call do
  def pipeline(data) do
    data
    |> Enum.filter(
    |> Enum.map(&(&1 + 1))
  end

  def heredoc do
    """
    unterminated heredoc #{1 +
    """
  end

  def last, do: Map.get(%{a: 1},
end
