defmodule Flow do
  def check(x) do
    if x > 10 do
      :big
    else
      :small
    end
  end

  def unless_example(user) do
    unless user.admin?, do: raise(ArgumentError, "not allowed")
    :ok
  end

  def cond_example(n) do
    cond do
      n < 0 -> :negative
      n == 0 -> :zero
      rem(n, 2) == 0 -> :even
      true -> :odd
    end
  end

  def with_example(params) do
    with {:ok, name} <- Map.fetch(params, "name"),
         {:ok, age} <- Map.fetch(params, "age"),
         true <- is_integer(age) do
      {:ok, %{name: name, age: age}}
    else
      :error -> {:error, :missing_field}
      false -> {:error, :bad_age}
    end
  end

  def try_example(fun) do
    try do
      fun.()
    rescue
      e in RuntimeError -> {:error, e.message}
      ArgumentError -> {:error, :argument}
    catch
      :exit, reason -> {:exit, reason}
      value -> {:thrown, value}
    else
      result -> {:ok, result}
    after
      IO.puts("cleanup")
    end
  end

  def receive_example do
    receive do
      {:ping, from} ->
        send(from, :pong)
        :handled

      :stop ->
        :stopped
    after
      5_000 -> :timeout
    end
  end

  def for_example(list) do
    for x <- list, x > 0, y <- [1, 2], into: %{} do
      {x * y, -x}
    end
  end

  def bitstring_for(bin) do
    for <<byte <- bin>>, byte != 0, do: byte + 1
  end
end
