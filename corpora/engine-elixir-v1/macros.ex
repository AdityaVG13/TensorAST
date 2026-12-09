defmodule MyMacros do
  defmacro unless_nil(value, do: block) do
    quote do
      case unquote(value) do
        nil -> nil
        _ -> unquote(block)
      end
    end
  end

  defmacro log_call(call) do
    {name, _meta, args} = call
    arity = length(args || [])

    quote bind_quoted: [name: name, arity: arity] do
      IO.puts("calling #{name}/#{arity}")
    end
  end

  defmacro __using__(opts) do
    prefix = Keyword.get(opts, :prefix, "app")

    quote location: :keep do
      import MyMacros
      @prefix unquote(prefix)
      Module.register_attribute(__MODULE__, :routes, accumulate: true)
      @before_compile MyMacros
    end
  end

  defmacro __before_compile__(env) do
    routes = Module.get_attribute(env.module, :routes)

    quote do
      def routes, do: unquote(Macro.escape(routes))
    end
  end

  def ast_example do
    quoted = quote(do: 1 + 2 * 3)
    Macro.to_string(quoted)
  end

  defmacrop private_helper(x), do: quote(do: unquote(x) * 2)

  def splice(list) do
    quote do
      [unquote_splicing(list)]
    end
  end
end
