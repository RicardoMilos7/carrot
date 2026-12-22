package org.radish.host;

import java.nio.charset.StandardCharsets;
import java.util.Random;

/** Host-JVM regression test. The Android SDK jar is used for type loading only. */
public final class RadishAndroidOffsetsTest {
    private static void equal(int expected, int actual) {
        if (actual != expected) throw new AssertionError(expected + " != " + actual);
    }

    private static void testOffsets(String s) {
        int prior = 0;
        for (int i = 0; i <= s.length(); ++i) {
            boolean split = i > 0 && i < s.length() && Character.isHighSurrogate(s.charAt(i - 1))
                    && Character.isLowSurrogate(s.charAt(i));
            equal(split ? i - 1 : i, RadishInputConnection.floorBoundary(s, i));
            equal(split ? i + 1 : i, RadishInputConnection.ceilBoundary(s, i));
            int bytes = RadishInputConnection.utf8Offset(s, i);
            if (split) {
                equal(-1, bytes);
                continue;
            }
            equal(s.substring(0, i).getBytes(StandardCharsets.UTF_8).length, bytes);
            equal(i, RadishInputConnection.utf16Offset(s, bytes));
            if (i > 0) {
                for (int mid = prior + 1; mid < bytes; ++mid) {
                    equal(-1, RadishInputConnection.utf16Offset(s, mid));
                }
            }
            prior = bytes;
        }
        equal(-1, RadishInputConnection.utf16Offset(s, -1));
        equal(-1, RadishInputConnection.utf16Offset(s, prior + 1));
        equal(-1, RadishInputConnection.utf8Offset(s, s.length() + 1));
    }

    public static void main(String[] args) {
        testOffsets("");
        testOffsets("A\u0000éñoき漢字🙂🚀🏳️‍🌈e\u0301");
        equal(-1, RadishInputConnection.utf8Offset("\uD800", 1));
        equal(-1, RadishInputConnection.utf8Offset("\uDC00", 1));
        equal(-1, RadishInputConnection.utf16Offset("\uD800", 4));
        equal(-1, RadishInputConnection.utf16Offset("\uDC00", 4));

        Random rng = new Random(1971);
        for (int i = 0; i < 1_000; ++i) {
            StringBuilder sample = new StringBuilder();
            for (int j = 0; j < 31; ++j) {
                int scalar = rng.nextInt(Character.MAX_CODE_POINT + 1);
                if (scalar < Character.MIN_SURROGATE || scalar > Character.MAX_SURROGATE) {
                    sample.appendCodePoint(scalar);
                }
            }
            testOffsets(sample.toString());
        }
    }
}
