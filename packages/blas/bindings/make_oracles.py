#!/usr/bin/env python3
"""Regenerate the checked-in BLAS numerical fixtures with NumPy and SciPy.

Run from any directory with numpy==2.3.5, scipy==1.17.0, and a Carrot
compiler on PATH. The test target never imports Python or downloads fixtures.
"""

from pathlib import Path
import subprocess

import numpy as np
import scipy
from scipy import linalg


def numbers(values):
    def literal(value):
        text = format(float(value), ".9g" if isinstance(value, np.float32) else ".16g")
        return text if "." in text or "e" in text else text + ".0"

    return "[" + ", ".join(literal(value) for value in np.ravel(values)) + "]"


def list_(values):
    return "List.from(" + numbers(values) + ")"


def call_lines(dtype):
    typ = "f32" if dtype == np.float32 else "f64"
    suffix = "_f32" if typ == "f32" else ""
    close = f"close_{typ}"
    close_list = f"close_list_{typ}"
    fp = lambda values: np.array(values, dtype=dtype)
    as_scalar = lambda value: numbers([value])[1:-1]
    tol = "5e-5" if typ == "f32" else "2e-12"

    def mat(name, values, mut=False, order="RowMajor"):
        layout = f"Layout.compact({values.shape[0]}, {values.shape[1]}, Order.{order})?"
        data = values.T if order == "ColumnMajor" else values
        return f"    let {'mut ' if mut else ''}{name} = Matrix<{typ}>.from_list({layout}, {list_(data)})?"

    def verify(actual, expected):
        return f"    {close_list}({actual}, {list_(expected)})"

    def scalar(actual, expect):
        return f"    {close}({actual}, {as_scalar(expect)})"

    def call(op, args):
        return f"blas.{op}{suffix}({args})?"

    out = f"""priv fn {close}(actual: {typ}, expected: {typ}) {{
    if !((actual - expected).abs() <= {tol} * expected.abs().max(1.0)) {{
        panic("oracle mismatch: actual {{actual}}, expected {{expected}}")
    }}
}}

priv fn {close_list}(actual: [{typ}], expected: List<{typ}>) {{
    assert_eq(actual.len(), expected.len())
    for i in 0..actual.len() {{
        {close}(actual[i], expected[i])
    }}
}}
"""
    x = fp([2, -3, 5, 4])
    y = fp([-1, 2, -0.5, 3])
    alpha = dtype(0.6)
    beta = dtype(0.3)
    a = fp([[1.25, 2.4, -3.3], [3.1, -0.4, 1.8]])
    v = fp([1.2, -2.5])
    orig = fp([0.75, -1.25, 1.5])
    triangle = fp([[1.5, -0.4, 2.1], [0.0, 3.2, 1.25], [0.0, 0.0, -2.7]])
    bx = fp([[2.1, -3.2, 5.2], [4.1, 2.8, -2.6], [0.25, 1.7, -3.1], [-9.2, 1.1, 4.2]])
    result = fp([[0.5, 1.25, -2.1, 0.25], [-3.1, 2.8, 3.3, -1.1]])
    symmetric = fp([[2.1, -1.2, 1.3], [5.4, 2.5, -3.6], [-6.4, -1, 2.6]])
    syrk = np.tril(alpha * (a.T @ a) + beta * symmetric) + np.triu(symmetric, k=1)

    cb = [
        '#[pass_env("LD_LIBRARY_PATH")]',
        '#[pass_env("OPENBLAS_NUM_THREADS")]',
        '#[pass_env("CARROT_TEST_BLAS_PROVIDER")]',
        '#[pass_env("CARROT_TEST_BLAS_FEATURE_DEFAULT")]',
        '#[pass_env("CARROT_TEST_BLAS_CBLAS")]',
        '#[pass_env("CARROT_TEST_BLAS_LAPACKE")]',
        f'test "NumPy SciPy CBLAS oracle {typ}" {{',
        '    let blas = optional_fixture_provider() orelse return skip("LP64 CBLAS is unavailable")',
        f"    let x: List<{typ}> = {list_(x)}",
        f"    let y: List<{typ}> = {list_(y)}",
        scalar(call("dot", "x.as_slice(), y.as_slice()"), np.dot(x, y)),
        scalar(call("nrm2", "x.as_slice()"), np.linalg.norm(x)),
        scalar(call("asum", "x.as_slice()"), np.abs(x).sum()),
        f"    assert_eq({call('iamax', 'x.as_slice()')}, Option.Some({np.argmax(np.abs(x))}))?",
        "    let mut y_edit = y",
        f"    {call('axpy', '0.6, x.as_slice(), &mut y_edit')}",
        verify("y_edit.as_slice()", alpha * x + y),
        f"    {call('scal', '0.3, &mut y_edit')}",
        verify("y_edit.as_slice()", beta * (alpha * x + y)),
        mat("a", a),
        f"    let input: List<{typ}> = {list_(v)}",
        f"    let mut out: List<{typ}> = {list_(orig)}",
        f"    {call('gemv', '0.6, &a, Transpose.Yes, input.as_slice(), 0.3, &mut out')}",
        verify("out.as_slice()", alpha * (a.T @ v) + beta * orig),
        "    let mut ger = a.clone()",
        f"    let original: List<{typ}> = {list_(orig)}",
        f"    {call('ger', '0.6, input.as_slice(), original.as_slice(), &mut ger')}",
        verify("ger.storage()", a + alpha * np.outer(v, orig)),
        mat("tri", triangle),
        "    let mut tri_rhs = original",
        f"    {call('trsv', '&tri, Triangle.Upper, Transpose.Yes, Diagonal.NonUnit, &mut tri_rhs')}",
        verify("tri_rhs.as_slice()", linalg.solve_triangular(triangle, orig, trans="T")),
        mat("product_b", bx),
        mat("product", result, True),
        f"    {call('gemm', '0.6, &a, Transpose.No, &product_b, Transpose.Yes, 0.3, &mut product')}",
        verify("product.storage()", alpha * (a @ bx.T) + beta * result),
        mat("rank_k", symmetric, True),
        f"    {call('syrk', 'Triangle.Lower, Transpose.Yes, 0.6, &a, 0.3, &mut rank_k')}",
        verify("rank_k.storage()", syrk),
        "    let mut matrix_rhs = a",
        f"    {call('trsm', 'Side.Right, Triangle.Upper, Transpose.No, Diagonal.NonUnit, 0.6, &tri, &mut matrix_rhs')}",
        verify("matrix_rhs.storage()", linalg.solve_triangular(triangle, alpha * a.T, trans="T").T),
        "}",
    ]
    system = fp([[0.1, 2.5, -1], [2.5, -1, 3], [1.75, 4.2, 2.2]])
    rhs = fp([[1.2, -2.1], [0.25, 2.7], [-1.6, 4.1]])
    tall = fp([[2.1, 1.0], [1.0, -0.5], [-3.0, 2.2], [4.0, 0.3]])
    noisy = fp([[2.3], [0.25], [-1.6], [4.1]])
    pd = fp([[6, -2.5, 1], [-2.5, 5.2, -0.9], [1, -0.9, 3.5]])
    nonreal = fp([[1, -2, 0.9], [2, 1, -1.6], [0, 0, 2.7]])
    lu, pivots, lu_info = linalg.lapack.get_lapack_funcs("getrf", (system,))(system)
    packed_qr, tau, _, qr_info = linalg.lapack.get_lapack_funcs("geqrf", (tall,))(tall)
    assert lu_info == qr_info == 0
    lpk = [
        '#[pass_env("LD_LIBRARY_PATH")]',
        '#[pass_env("OPENBLAS_NUM_THREADS")]',
        '#[pass_env("CARROT_TEST_BLAS_PROVIDER")]',
        '#[pass_env("CARROT_TEST_BLAS_FEATURE_DEFAULT")]',
        '#[pass_env("CARROT_TEST_BLAS_CBLAS")]',
        '#[pass_env("CARROT_TEST_BLAS_LAPACKE")]',
        f'test "NumPy SciPy LAPACK oracle {typ}" {{',
        '    let blas = optional_fixture_provider() orelse return skip("LP64 CBLAS is unavailable")',
        f'    if !fixture_lapack_available(&blas, "LAPACKE_{typ == "f32" and "s" or "d"}gesdd", "{typ == "f32" and "s" or "d"}gesdd$NEWLAPACK") {{',
        '        return skip("required LP64 LAPACK routines unavailable")',
        '    }',
        mat("a", system, order="ColumnMajor"),
        mat("rhs", rhs, order="ColumnMajor"),
        "    let mut original = a.clone()",
        "    let mut direct = rhs.clone()",
        f"    {call('gesv', '&mut original, &mut direct')}",
        verify("direct.storage()", np.linalg.solve(system, rhs).T),
        f"    let factor = {call('getrf','a.clone()')}",
        verify("factor.factors().copy_storage().as_slice()", lu.T),
        f"    assert_eq(factor.pivots(), List.from({[int(i) + 1 for i in pivots]}))?",
        "    let mut reused = rhs.clone()",
        f"    {call('getrs','&factor, Transpose.Yes, &mut reused')}",
        verify("reused.storage()", np.linalg.solve(system.T, rhs).T),
        f"    let inverse = {call('getri','factor')}",
        verify("inverse.storage()", np.linalg.inv(system).T),
        scalar(call("determinant", "a"), np.linalg.det(system)),
        mat("positive", pd, True, order="ColumnMajor"),
        f"    {call('potrf','Triangle.Lower, &mut positive')}",
        verify("positive.storage()", (np.linalg.cholesky(pd) + np.triu(pd, k=1)).T),
        "    let mut positive_rhs = rhs",
        f"    {call('potrs','Triangle.Lower, &positive, &mut positive_rhs')}",
        verify("positive_rhs.storage()", np.linalg.solve(pd, rhs).T),
        mat("tall", tall, order="ColumnMajor"),
        "    let mut qr = tall.clone()",
        f"    let tau = {call('geqrf', '&mut qr')}",
        verify("tau.as_slice()", tau),
        verify("qr.storage()", packed_qr.T),
        "    let mut least = tall.clone()",
        mat("least_rhs", noisy, True, order="ColumnMajor"),
        f"    {call('gels', 'Transpose.No, &mut least, &mut least_rhs')}",
        "    let actual = least_rhs.storage()",
        verify("actual[0..2]", np.linalg.lstsq(tall, noisy, rcond=None)[0]),
        mat("symmetric", pd, True, order="ColumnMajor"),
        f"    let eigen = {call('syev', 'Triangle.Lower, &mut symmetric')}",
        verify("eigen.as_slice()", np.linalg.eigvalsh(pd)),
        mat("general", nonreal, True, order="ColumnMajor"),
        f"    let general = {call('geev', '&mut general')}",
        "    assert_eq(general.real.len(), 3)?",
        "    assert_eq(general.imag.len(), 3)?",
    ]
    # Some vendors order groups differently; each fixture value is distinct.
    for value in np.linalg.eigvals(nonreal):
        re, im = as_scalar(value.real), as_scalar(value.imag)
        lpk += [
            "    let mut seen = 0",
            "    for j in 0..general.real.len() {",
            f"        if (general.real[j] - ({re})).abs() <= {tol} && (general.imag[j] - ({im})).abs() <= {tol} {{",
            "            seen = seen + 1",
            "        }",
            "    }",
            "    assert_eq(seen, 1)?",
        ]
    lpk += [
        "    let mut tall = tall",
        f"    let svd = {call('gesdd', '&mut tall')}",
        verify("svd.singular_values.as_slice()", np.linalg.svd(tall, compute_uv=False)),
        "}",
    ]
    return out + "\n" + "\n".join(cb) + "\n\n" + "\n".join(lpk) + "\n"


def main():
    if (np.__version__, scipy.__version__) != ("2.3.5", "1.17.0"):
        raise SystemExit("use NumPy 2.3.5 and SciPy 1.17.0 to regenerate the checked-in oracle")
    dest = Path(__file__).resolve().parents[1] / "src" / "oracle_tests.ct"
    header = """//! Generated with NumPy 2.3.5 and SciPy 1.17.0 by bindings/make_oracles.py.
//! Native vendor checks against committed values; Python is not needed to run them.

priv use std.testing.pass_env
priv use blas.{Diagonal, Layout, Matrix, Order, Side, Transpose, Triangle}
priv use provider_tests.{fixture_lapack_available, optional_fixture_provider}

"""
    dest.write_text(header + call_lines(np.float64) + "\n" + call_lines(np.float32), encoding="utf-8")
    subprocess.run(["carrot", "fmt", str(dest)], check=True)


if __name__ == "__main__":
    main()
