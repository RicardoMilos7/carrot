using System;
using System.Collections.Generic;
using System.Threading.Tasks;
namespace Demo;
/// <summary>Friendly static root API.</summary>
public static class Api {
  /// <summary>Return the transitive dependency value.</summary>
  public static int Number() => Dep.Value.Number();
  public static int Slow(int milliseconds) { System.Threading.Thread.Sleep(milliseconds); return milliseconds; }
  public static ValueTask<int> AsyncValue() => ValueTask.FromResult(2);
  public static string Echo(string value) => value;
  public static byte[] EchoBytes(byte[] value) => value;
  public static List<int> EchoList(List<int> values) => values;
  public static Dictionary<string, int> EchoMap(Dictionary<string,int> values) => values;
  public static string? Maybe(bool flag) => flag ? "yes" : null;
  public static Pair EchoPair(Pair pair) => pair;
  public static Person EchoPerson(Person person) => person;
  public static IValue MakeInterface(int start) => new Counter(start);
  public static int DisposedAsync() => AsyncHandle.Disposed;
  public static int DisposedSync() => Counter.Disposed;
  public static Color EchoColor(Color color) => color;
  public static int Fail() => throw new ArgumentException("failure");
  public static Task<int> Async() => Task.FromResult(3);
  public static T Generic<T>(T v) => v;
  public static void Ref(ref int v) => v++;
  public static Counter Make(int start) => new Counter(start);
}
public record struct Pair(int X, string Name);
public enum Color { Red=1, Blue=5 }
public record Person(string Name, int Age);
public interface IValue { int Value { get; } int Add(int n); }
public sealed class Counter : IDisposable, IValue {
  internal static int Disposed;
  public Counter(int start) { Value = start; }
  public int Value { get; set; }
  public int Add(int n) { Value += n; return Value; }
  public void Dispose() { Disposed = Value; Value = -1; }
}

public sealed class AsyncHandle : IAsyncDisposable {
  internal static int Disposed;
  public AsyncHandle(int state) { State = state; }
  public int State { get; }
  public ValueTask DisposeAsync() { Disposed = State; return ValueTask.CompletedTask; }
}
