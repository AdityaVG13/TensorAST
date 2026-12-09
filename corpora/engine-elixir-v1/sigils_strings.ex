defmodule Text do
  @re ~r/^(?<user>[a-z0-9_.]+)@(?<host>[a-z.]+)$/i
  @words ~w(alpha beta gamma)a
  @path ~S(C:\Users\name)

  def greet(name), do: "Hello, #{String.capitalize(name)}!\n"

  def charlists do
    single = 'hello'
    interpolated = 'value: #{1 + 2}'
    {single, interpolated}
  end

  def escapes do
    "tab\there \"quoted\" unicode \u00e9 hex \x41 and \\ backslash"
  end

  def sigils do
    [
      ~s{curly #{1}},
      ~s[square],
      ~s<angle>,
      ~s|bar|,
      ~c"charlist",
      ~D[2024-01-15],
      ~T[13:45:00],
      ~N[2024-01-15 13:45:00],
      ~U[2024-01-15 13:45:00Z],
      ~r{a\}b}u,
      ~S"no #{interp} here",
      ~R/a\/b/
    ]
  end

  def html(assigns) do
    ~H"""
    <div class="card">
      <h1><%= @title %></h1>
      <p>Raw \n stays</p>
    </div>
    """
  end

  def doc do
    """
    Multi-line text with #{"interpolation"} and "quotes".
      Indented line with \t tab.
    Done.
    """
  end

  def match_email(s) do
    case Regex.named_captures(@re, s) do
      %{"user" => u, "host" => h} -> {:ok, u, h}
      nil -> :error
    end
  end
end
