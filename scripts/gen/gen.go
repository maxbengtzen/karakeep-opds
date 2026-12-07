// Generates src/entities.rs and src/fold.rs from Go's html entity table and unicode.SimpleFold,
// so that unescaping and case folding behave exactly like the Go version did. Run it from this
// directory with the Go version named in the output, then move the files to src/:
//
//	go run gen.go && mv entities.rs fold.rs ../../src/
package main

import (
	"fmt"
	"os"
	"sort"
	"unicode"
)

func main() {
	entity, entity2 := entityMaps()
	f, _ := os.Create("entities.rs")
	fmt.Fprintln(f, "// Generated from Go 1.27.4's html/entity.go (scripts/gen). Do not edit.")
	fmt.Fprintln(f, "// Sorted by name; the second char is '\\0' for single-character entities.")
	type e struct {
		k    string
		a, b rune
	}
	var all []e
	for k, v := range entity {
		all = append(all, e{k, v, 0})
	}
	for k, v := range entity2 {
		all = append(all, e{k, v[0], v[1]})
	}
	sort.Slice(all, func(i, j int) bool { return all[i].k < all[j].k })
	fmt.Fprintf(f, "pub static ENTITIES: [(&str, char, char); %d] = [\n", len(all))
	for _, x := range all {
		fmt.Fprintf(f, "    (%q, '\\u{%x}', '\\u{%x}'),\n", x.k, x.a, x.b)
	}
	fmt.Fprintln(f, "];")
	f.Close()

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
