using System.ComponentModel.DataAnnotations;
using System.Text.Json.Serialization;

var builder = WebApplication.CreateSlimBuilder(args);
builder.Logging.ClearProviders();
builder.WebHost.UseUrls($"http://127.0.0.1:{Environment.GetEnvironmentVariable("PORT")}");
builder.Services.AddValidation();
builder.Services.ConfigureHttpJsonOptions(o => o.SerializerOptions.TypeInfoResolverChain.Insert(0, AppJson.Default));
var app = builder.Build();

app.MapGet("/api/plaintext", () => "Hello, World!");
app.MapGet("/api/json", () => new Message("Hello, World!"));
app.MapPost("/api/users/{id:long}/orders", (long id, Order order) =>
    new Receipt(id, order.Items.Count, order.Items.Sum(i => i.Quantity * i.PriceCents)));
app.Run();

public record Message([property: JsonPropertyName("message")] string Text);

public class Item
{
    [Required, StringLength(20, MinimumLength = 1), JsonPropertyName("sku")] public string Sku { get; set; } = "";
    [Range(1, 100), JsonPropertyName("quantity")] public int Quantity { get; set; }
    [Range(1, long.MaxValue), JsonPropertyName("price_cents")] public long PriceCents { get; set; }
}

public class Order
{
    [Required, EmailAddress, JsonPropertyName("email")] public string Email { get; set; } = "";
    [StringLength(200), JsonPropertyName("note")] public string? Note { get; set; }
    [Required, MinLength(1), MaxLength(50), JsonPropertyName("items")] public List<Item> Items { get; set; } = [];
}

public record Receipt(
    [property: JsonPropertyName("user_id")] long UserId,
    [property: JsonPropertyName("lines")] int Lines,
    [property: JsonPropertyName("total_cents")] long TotalCents);

[JsonSerializable(typeof(Message))]
[JsonSerializable(typeof(Order))]
[JsonSerializable(typeof(Receipt))]
[JsonSerializable(typeof(Microsoft.AspNetCore.Http.HttpValidationProblemDetails))]
internal partial class AppJson : JsonSerializerContext;
