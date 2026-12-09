defmodule MyApp.CounterTest do
  use ExUnit.Case, async: true
  doctest MyApp.Counter

  alias MyApp.Counter

  setup do
    {:ok, pid} = Counter.start_link(5)
    %{pid: pid}
  end

  describe "increment/2" do
    test "adds the default step", %{pid: pid} do
      :ok = Counter.increment(pid)
      assert Counter.value(pid) == 6
    end

    test "adds a custom step", %{pid: pid} do
      Counter.increment(pid, 10)
      assert Counter.value(pid) == 15
      refute Counter.value(pid) == 5
    end
  end

  test "raises on bad input" do
    assert_raise FunctionClauseError, fn ->
      Counter.start_link("nope")
    end
  end

  @tag :slow
  test "receives messages" do
    send(self(), {:hello, "world"})
    assert_receive {:hello, msg}, 500
    assert msg =~ ~r/wor/
  end

  test "pattern assertions" do
    assert {:ok, %{id: id}} = {:ok, %{id: 42}}
    assert id in 40..50
    assert [_ | _] = [1, 2]
  end
end
