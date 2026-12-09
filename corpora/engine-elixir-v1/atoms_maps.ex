defmodule Config.Loader do
  @defaults %{port: 4000, host: "localhost", "legacy key": true}

  def defaults, do: @defaults

  def atoms do
    [:ok, :error, :"with spaces", :'single quoted', :+, :==, :"#{"dyn"}amic", Foo.Bar, nil, true, false]
  end

  def merge(opts) when is_list(opts) do
    opts
    |> Keyword.take([:port, :host])
    |> Map.new()
    |> then(&Map.merge(@defaults, &1))
  end

  def update(config) do
    %{config | port: config.port + 1, host: String.upcase(config.host)}
  end

  def nested do
    %{
      "database" => %{"user" => "admin", "pool" => 10},
      "cache" => [ttl: 60, backend: :ets],
      "flags" => %{debug?: false, "quoted key": :yes}
    }
  end

  def struct_example do
    %URI{scheme: "https", host: "example.com", port: 443}
  end

  def access(map) do
    {map[:port], map.host, get_in(map, [:db, :user]), put_in(map[:db][:pool], 5)}
  end

  def keyword_call do
    Keyword.merge([a: 1, b: 2], c: 3, d: [e: 4])
  end
end
