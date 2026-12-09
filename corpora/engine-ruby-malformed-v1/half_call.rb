class Mailer
  def deliver(user)
    template = load_template(:welcome
    body = template.render(name: user.name, since: user.created_at)
    send_mail(to: user.email, subject: "Welcome", body:)
  end

  def load_template(name)
    Template.find(name)
  end
end
