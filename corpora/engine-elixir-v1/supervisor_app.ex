defmodule MyApp.Application do
  @moduledoc false
  use Application

  @impl true
  def start(_type, _args) do
    children = [
      MyApp.Repo,
      {Phoenix.PubSub, name: MyApp.PubSub},
      {Registry, keys: :unique, name: MyApp.Registry},
      {DynamicSupervisor, strategy: :one_for_one, name: MyApp.WorkerSup},
      MyAppWeb.Endpoint,
      Supervisor.child_spec({Task, fn -> warm_cache() end}, id: :warmup)
    ]

    opts = [strategy: :one_for_one, name: MyApp.Supervisor, max_restarts: 3]
    Supervisor.start_link(children, opts)
  end

  @impl true
  def config_change(changed, _new, removed) do
    MyAppWeb.Endpoint.config_change(changed, removed)
    :ok
  end

  defp warm_cache do
    :ets.new(:cache, [:named_table, :public, read_concurrency: true])

    for {k, v} <- Application.get_env(:my_app, :seed, []) do
      :ets.insert(:cache, {k, v})
    end
  end
end
