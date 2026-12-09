defmodule MyApp.Accounts.User do
  use Ecto.Schema
  import Ecto.Changeset

  @primary_key {:id, :binary_id, autogenerate: true}
  @required ~w(email name)a
  @optional ~w(bio age)a

  schema "users" do
    field :email, :string
    field :name, :string
    field :bio, :string, default: ""
    field :age, :integer
    field :password, :string, virtual: true, redact: true
    has_many :posts, MyApp.Blog.Post
    belongs_to :org, MyApp.Accounts.Org, type: :binary_id

    timestamps(type: :utc_datetime)
  end

  def changeset(user, attrs) do
    user
    |> cast(attrs, @required ++ @optional)
    |> validate_required(@required)
    |> validate_format(:email, ~r/@/, message: "must contain @")
    |> validate_length(:name, min: 2, max: 80)
    |> validate_number(:age, greater_than_or_equal_to: 0)
    |> unique_constraint(:email)
    |> put_hash()
  end

  defp put_hash(%Ecto.Changeset{valid?: true, changes: %{password: pw}} = cs) do
    change(cs, password_hash: Base.encode16(:crypto.hash(:sha256, pw)))
  end

  defp put_hash(cs), do: cs
end
