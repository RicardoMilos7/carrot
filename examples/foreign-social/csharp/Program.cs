using Carrot.Interop;

if (args.Length != 2 || !int.TryParse(args[1], out int port) || port is < 1 or > 65535)
    throw new ArgumentException("Expected the Carrot runner path and a loopback port");

var exports = new CarrotExports(new CarrotModule(Path.GetFullPath(args[0]), TimeSpan.FromSeconds(5)));
var posts = new List<CarrotExports.Dto_Post>();
var builder = WebApplication.CreateBuilder([]);
builder.WebHost.ConfigureKestrel(options =>
{
    options.Limits.MaxRequestBodySize = 4096;
    options.ListenLocalhost(port);
});
var app = builder.Build();
app.MapGet("/health", () => Results.Text("ok"));
app.MapGet("/posts", () =>
{
    lock (posts) return Results.Ok(posts.ToArray());
});
app.MapPost("/posts", (NewPost request) =>
{
    if (request.Author is null || request.Body is null)
        return Results.BadRequest();
    lock (posts)
    {
        if (posts.Count >= 128) return Results.StatusCode(409);
        var post = exports.make_post(request.Author, request.Body);
        if (post is null) return Results.BadRequest();
        posts.Add(post);
        return Results.Json(post, statusCode: 201);
    }
});
app.Run();

internal sealed record NewPost(string? Author, string? Body);
