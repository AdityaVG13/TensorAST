defmodule Report do
  alias MyApp.{Repo, Order, Customer}
  import Ecto.Query, only: [from: 2]

  def monthly_totals(month) do
    from(o in Order,
      where: o.month == ^month and o.status not in [:cancelled, :refunded],
      select: {o.customer_id, o.total}
    )
    |> Repo.all()
    |> Enum.group_by(fn {id, _} -> id end, fn {_, total} -> total end)
    |> Enum.map(fn {id, totals} -> {id, Enum.sum(totals)} end)
    |> Enum.sort_by(&elem(&1, 1), :desc)
    |> Enum.take(10)
  end

  def names(ids) do
    ids
    # look up each customer
    |> Enum.map(&Repo.get(Customer, &1))
    |> Enum.reject(&is_nil/1)
    |> Enum.map(& &1.name)
  end

  def score(a, b) do
    total =
      a.points * 2 +
        b.points * 3 -
        penalty(a)

    total
    |> max(0)
    |> min(100)
  end

  defp penalty(%{late: true}), do: 5
  defp penalty(_), do: 0

  def ranges do
    1..10
    |> Stream.filter(&(rem(&1, 2) == 0))
    |> Enum.to_list()
    |> Kernel.++([100, 200])
  end
end
