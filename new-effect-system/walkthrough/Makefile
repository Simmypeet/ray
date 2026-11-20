# Builds paper.pdf. The code excerpts are cut from ../src and ../test by gen.py, by name,
# so the paper always shows the code as it is.
paper.pdf: paper.tex preamble.tex gen.py trace.log $(wildcard ../src/*.flix) $(wildcard ../test/*.flix)
	python3 gen.py
	latexmk -lualatex -interaction=nonstopmode -halt-on-error -outdir=build paper.tex
	cp build/paper.pdf paper.pdf

# Reruns the traces of the section "Traces". trace.py copies the prototype to build/trace,
# adds printing to the copy, and writes what it prints to trace.log. The prototype itself
# is not touched.
trace:
	python3 trace.py

trace.log:
	python3 trace.py

clean:
	rm -rf build snip

.PHONY: clean trace
