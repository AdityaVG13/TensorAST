def document(title)
  <<~HTML
    <section>
      <h1>#{title}</h1>
    </section>
  HTML
end
puts document("Workspace")
