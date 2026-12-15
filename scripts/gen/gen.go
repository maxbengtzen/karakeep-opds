// Generates src/fold.rs from Go's unicode.SimpleFold, so that case folding behaves exactly like
// the Go version did. Run it from this directory with the Go version named in the output, then
// move the file to src/:
//
//	go run gen.go && mv fold.rs ../../src/
package main

import (
	"fmt"
	"os"
	"unicode"
)

func main() {
	g, _ := os.Create("fold.rs")
	fmt.Fprintln(g, "// Generated from Go 1.27.4's unicode.SimpleFold (scripts/gen). Do not edit.")
	fmt.Fprintln(g, "// Each character whose case-fold orbit has a smaller member, mapped to the orbit's smallest member.")
	var pairs [][2]rune
	for r := rune(0); r <= unicode.MaxRune; r++ {
		min := r
		for x := unicode.SimpleFold(r); x != r; x = unicode.SimpleFold(x) {
			if x < min {
				min = x
			}
		}
		if min != r {
			pairs = append(pairs, [2]rune{r, min})
		}
	}
	fmt.Fprintf(g, "pub static FOLD: [(char, char); %d] = [\n", len(pairs))
	for _, p := range pairs {
		fmt.Fprintf(g, "    ('\\u{%x}', '\\u{%x}'),\n", p[0], p[1])
	}
	fmt.Fprintln(g, "];")
	g.Close()
}
