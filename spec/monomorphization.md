# Instantiating generics: the depth limit (issues #1916, #2173, #2174)

The compiler makes one copy of a generic for each set of type arguments a program uses. A program can be as large as it
likes: nothing counts its functions, its types, or its instances. The one thing that cannot be compiled is a generic that
instantiates itself with larger arguments without end, and one limit, on the depth of that recursion, stops it.

**MI1. No limit on size.** The number of functions, types, and instances of a program is not limited, and neither is the
number of instances of one generic, how deep its types nest, or how long a chain of different generics is. Memory and
time are the only bounds.
Tests: `more_plain_items_than_the_old_cap`, `more_instances_than_the_old_cap`,
`tests/m07_generics/wide_specialization_set.ct`, `tests/m07_generics/unit/src/instantiation_chain.ct`.

**MI2. Depth.** Each instance was first asked for by the signature, the fields, or the body of another instance, or by
code that is not generic. Following that back gives the *instantiation chain* of the instance. The *depth* of an instance
of a generic `G` is how many times its chain instantiated `G`, after the first, with larger arguments than the
instances of `G` before it. Arguments are larger when

- their types nest deeper than in every instance of `G` before it in the chain (`W<W<i32>>` after `W<i32>`), or
- they have const arguments, array lengths, or `impl` return types, and these are not those of the instance of `G`
  before it. A const argument can grow or shrink without end, so any change counts.

The type a method belongs to counts among its arguments. A generic that does not reach itself has depth 0, and so has
recursion that uses the same arguments again (`fact<T>` calling `fact<T>`), however long the chain is. Two uses of one
generic by the same code are not a chain: `it.skip(0).skip(0)` written out a thousand times has depth 0.
Tests: `tests/m07_generics/unit/src/instantiation_chain.ct`, `a_chain_of_different_generics_has_no_depth`.

**MI3. The limit.** An instance deeper than the limit is an error, `E0181`. The limit is 128, or what
`--instantiation-depth <n>` says, in every command that checks a program. A package whose generics recurse deeper, and
end, can say so in its manifest, and then the packages that use it need no option:

```toml
[package]
name = "deep"
instantiation-depth = 256
```

The option comes first. Without it the largest `instantiation-depth` of the packages in the program applies to all of the
program, as an instance chain can pass through several packages. `0` and what is not a number are errors: a usage error
for the option, and an error at its line for the key. A workspace member does not inherit the key.
Tests: `tests/check/instantiation_depth.ct`, `the_limit_is_the_deepest_instance_that_compiles`,
`a_manifest_raises_the_limit`, `the_instantiation_depth_of_a_manifest`, the unit tests of the command lines.

**MI4. Recursion that branches.** A generic that instantiates itself in two ways doubles its instances at each level, so
no compiler can make all those of 128 levels. The compiler makes every instance that is not part of a growing recursion
as soon as it is asked for. Of those that are, it makes a bounded number at a time, the longest chains first, and
fewer the deeper the recursion is. A recursion without end so reaches the limit after a small number of instances. When
the chains stop getting longer, the number goes up again until everything that was asked for is made, so a finite
recursion compiles whole. The order of instances is an implementation detail and changes no program's meaning.
Tests: `tests/m07_generics/expanding_monomorph_budget.ct`, `tests/check/err_instance_limit.ct`,
`a_finite_recursion_that_branches_compiles`.

**MI5. The error.** `E0181` is reported once, and it is the only error of the program: compilation stops there, and what
else could be said would follow from the instances that were not made. It points at the use that went past the limit in
the program's own code when there is one in the chain, else at a declaration of the program that takes part. It labels the
generic, prints the instantiation chain with its middle left out, and names the option and the key that raise the limit.
Tests: `the_limit_is_the_only_error`, `tests/m07_generics/recursion_limit.ct`, `recursion_limit_type.ct`,
`recursion_limit_shared.ct`, `tests/check/golden/err_instance_limit.txt`.

## Decisions

- **Why depth, and no count.** Earlier compilers stopped at a fixed number of items (200,000 at last), and at 64
  instances of a generic whose types nested deep. A large finite program could reach either, and the error then blamed
  a recursion that was not there. Only depth tells the two apart.
- **Why types do not count.** The nesting of a type used to be limited too, which rejected long chains of iterator
  adapters written out by hand.
- **Why the error is at the use.** The count was reported at line 1, as no one use was to blame. A depth has a chain.
