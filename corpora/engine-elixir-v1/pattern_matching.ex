defmodule Shapes do
  def area({:circle, r}), do: :math.pi() * r * r
  def area({:rect, w, h}), do: w * h
  def area({:triangle, b, h}) when b > 0 and h > 0, do: 0.5 * b * h
  def area(_), do: {:error, :unknown_shape}

  def classify(list) when is_list(list) do
    case list do
      [] -> :empty
      [_] -> :singleton
      [a, a | _] -> :starts_with_pair
      [head | tail] when length(tail) > 10 -> {:long, head}
      _ -> :other
    end
  end

  def parse_header(<<"HDR", version::8, size::16-big, rest::binary>>) do
    {:ok, version, size, rest}
  end

  def parse_header(_other), do: :error

  def describe(%{name: name, age: age} = person) when age >= 18 do
    "#{name} is an adult (#{age})"
  end

  def describe(%{name: name}), do: "#{name} is a minor"

  def swap({a, b}), do: {b, a}

  def first_ok(results) do
    Enum.find_value(results, fn
      {:ok, value} -> value
      {:error, _reason} -> nil
    end)
  end

  def pin_match(expected, value) do
    case value do
      ^expected -> true
      _ -> false
    end
  end
end
