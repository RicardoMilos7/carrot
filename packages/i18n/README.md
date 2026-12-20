# `i18n`

Locale-aware formatting of numbers, currencies, dates, times, plurals, and Fluent (`.ftl`) messages (issue #583;
[`spec/i18n.md`](https://github.com/RicardoMilos7/carrot/blob/main/spec/i18n.md)).

Builds on [`datetime`](https://github.com/RicardoMilos7/carrot/blob/main/packages/datetime/README.md) (#566) and
[`unicode`](https://github.com/RicardoMilos7/carrot/blob/main/packages/unicode/README.md) (#581) with compact,
pure-Carrot CLDR 45 data.

## Usage

```carrot
use datetime.Date
use i18n.{
    Args,
    Bundle,
    DateStyle,
    Locale,
    NumberFormat,
    check_ftl,
    check_message,
    format_date,
}

const EN_FTL: str = check_ftl(
    r#"items = { $count ->
    [0] No items
    [one] One item
   *[other] { NUMBER($count) } items
}
"#,
)
const MSG_ITEMS: str = check_message(EN_FTL, "items", "count")

fn main(): Result<()> {
    let en = Locale.parse("en-US")?
    let de = Locale.parse("de-DE")?

    println(NumberFormat.for_locale(&de).format_currency(1234.5, "EUR")?)
    println(format_date(&en, &Date.new(2026, 3, 15)?, DateStyle.Long))

    let bundle = Bundle.from_ftl(en, EN_FTL)?
    println(bundle.format(MSG_ITEMS, &Args.new().set_i64("count", 1234))?)
    Result.Ok(())
}
```

## Features

- **BCP 47 locales (`Locale`)**: strict and lenient parsing, canonicalization, legacy aliases (`iw`→`he`, `zh-cn`→`zh-Hans-CN`), Unicode `-u-` extensions (`nu`, `hc`), CLDR parent fallback chains, RFC 4647 negotiation, and writing direction via `unicode.Direction`.
- **CLDR plural rules (`PluralRules`, `PluralOperands`)**: cardinal and ordinal rules across 40+ languages with exact decimal operand support (`1.0` vs `1`).
- **Numbers & currencies (`NumberFormat`)**: grouping (including Indian 3/2/2 and Spanish minimum grouping digits), numbering systems (`Latn`, `Arab`, `ArabExt`, `Deva`, `Beng`), rounding modes (`HalfUp`, `HalfEven`, `Truncate`), percent/permille/compact formatting, and ISO 4217 currencies (0, 2, and 3 minor units).
- **Dates & times (`DateFormat`)**: CLDR `Short`/`Medium`/`Long`/`Full` styles and LDML patterns over `datetime` types with `-u-hc-` overrides.
- **Fluent messages (`Bundle`, `Catalog`)**: messages, attributes, terms, select expressions, built-in `NUMBER`/`CURRENCY`/`PERCENT`/`DATETIME`/`PLURAL`/`ORDINAL` functions, optional Unicode FSI/PDI bidi isolation, `load_file`/`load_dir`, `trim_to`, and cycle detection.
- **Compile-time checking**: `check_ftl`, `validate_ftl`, `check_message`, and `validate_message` run inside `const` bindings using Carrot's pure constant evaluator.
