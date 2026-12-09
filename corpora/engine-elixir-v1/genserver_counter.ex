defmodule MyApp.Counter do
  @moduledoc """
  A simple counter implemented as a GenServer.

  ## Examples

      iex> {:ok, pid} = MyApp.Counter.start_link(0)
      iex> MyApp.Counter.increment(pid)
      :ok
  """
  use GenServer
  require Logger

  @default_step 1

  # Client API

  @doc "Starts the counter with an initial value."
  @spec start_link(integer()) :: GenServer.on_start()
  def start_link(initial \\ 0) when is_integer(initial) do
    GenServer.start_link(__MODULE__, initial, name: __MODULE__)
  end

  def increment(pid, step \\ @default_step) do
    GenServer.cast(pid, {:increment, step})
  end

  def value(pid), do: GenServer.call(pid, :value)

  # Server callbacks

  @impl true
  def init(initial) do
    Logger.info("counter starting at #{initial}")
    {:ok, %{count: initial, history: []}}
  end

  @impl true
  def handle_cast({:increment, step}, %{count: count} = state) do
    new_state =
      state
      |> Map.put(:count, count + step)
      |> Map.update!(:history, &[count | &1])

    {:noreply, new_state}
  end

  @impl true
  def handle_call(:value, _from, state) do
    {:reply, state.count, state}
  end

  @impl true
  def handle_info(msg, state) do
    Logger.warning("unexpected message: #{inspect(msg)}")
    {:noreply, state}
  end
end
