# English base catalog
-app = Carrot
hello = Hello, { $name }!
items = { $count ->
    [0] No items
    [one] One item
   *[other] { NUMBER($count) } items
}
only-en = Fallback text
welcome = Welcome to { -app }, { $name }!
