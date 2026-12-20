    // Present only in adapters with inspected Kotlin suspend declarations. The standard
    // Kotlin continuation ABI comes from the same verified dependency classpath.
    private interface KotlinSuspend<T> {
        Object start(kotlin.coroutines.Continuation<T> continuation) throws Throwable;
    }

    private static final class KotlinCompletion<T> implements kotlin.coroutines.Continuation<T> {
        final java.util.concurrent.CompletableFuture<Object> done = new java.util.concurrent.CompletableFuture<>();

        @Override public kotlin.coroutines.CoroutineContext getContext() {
            return kotlin.coroutines.EmptyCoroutineContext.INSTANCE;
        }

        @Override public void resumeWith(Object value) {
            try {
                kotlin.ResultKt.throwOnFailure(value);
                done.complete(value);
            } catch (Throwable failure) {
                done.completeExceptionally(failure);
            }
        }
    }

    private static <T> Object awaitKotlin(KotlinSuspend<T> start) throws Throwable {
        KotlinCompletion<T> completion = new KotlinCompletion<>();
        Object direct = start.start(completion);
        if (direct != kotlin.coroutines.intrinsics.IntrinsicsKt.getCOROUTINE_SUSPENDED()) return direct;
        try {
            return completion.done.get(9, java.util.concurrent.TimeUnit.SECONDS);
        } catch (java.util.concurrent.ExecutionException failure) {
            throw failure.getCause();
        }
    }
