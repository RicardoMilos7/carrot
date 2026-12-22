<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{% block title %}__NAME__{% endblock %}</title>
  <link rel="stylesheet" href="{{ asset("app.css") }}">
</head>
<body>
  <main>
    {% for message in flash %}
    <p class="flash {{ message.level }}" role="status">{{ message.text }}</p>
    {% endfor %}
    {% block content %}{% endblock %}
  </main>
</body>
</html>
