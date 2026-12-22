{% extends "layout.html" %}
{% block content %}
<h1>__NAME__</h1>
<form method="post" action="/notes">
  {{ csrf_field }}
  <label for="text">New note</label>
  <input id="text" name="text" value="{{ old.text | default("") }}" maxlength="200" required>
  {% if errors.text | default("") %}<p class="error">{{ errors.text }}</p>{% endif %}
  <button type="submit">Add</button>
</form>
<ul>
  {% for note in notes %}
  <li>{{ note }}</li>
  {% else %}
  <li class="empty">No notes yet.</li>
  {% endfor %}
</ul>
{% endblock %}
