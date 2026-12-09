defprotocol Size do
  @doc "Calculates the size of a data structure"
  @fallback_to_any true
  def size(data)
end

defimpl Size, for: BitString do
  def size(string), do: byte_size(string)
end

defimpl Size, for: Map do
  def size(map), do: map_size(map)
end

defimpl Size, for: Any do
  def size(_), do: 0
end

defmodule User do
  @enforce_keys [:id]
  defstruct [:id, name: "anonymous", roles: []]

  @type t :: %__MODULE__{
          id: pos_integer(),
          name: String.t(),
          roles: [atom()]
        }

  defimpl String.Chars do
    def to_string(%User{name: name}), do: "User<#{name}>"
  end

  defimpl Inspect do
    import Inspect.Algebra

    def inspect(user, opts) do
      concat(["#User<", to_doc(user.id, opts), ">"])
    end
  end
end

defmodule Behaviour.Store do
  @callback get(key :: term()) :: {:ok, term()} | :error
  @callback put(key :: term(), value :: term()) :: :ok
  @optional_callbacks put: 2
end
