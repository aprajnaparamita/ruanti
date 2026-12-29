# Expected values from Luanti

`expected.txt` holds what Luanti's own code computes for real models and for the ones in
`handmade/`: vertices, indices, joints, tracks, boxes, and joint transforms and skinned vertices in
a number of poses. `../reference.rs` compares this crate with it.

- `harness.cpp` loads models with `irr/src` of an unmodified Luanti and prints the values. Nothing
  is drawn, so no window or GPU is needed.
- `build.sh` compiles it. It needs a C++17 compiler and zlib.
- `list.sh` lists the models.
- `handmade.py` writes the models in `handmade/`. They cover what real models rarely use.

To make the values again, for example for a new Luanti version:

    python3 handmade.py handmade
    sh build.sh ~/luanti /tmp/harness
    sh list.sh ~/mineclonia ~/luanti > /tmp/harness/list.txt
    /tmp/harness/harness 2 < /tmp/harness/list.txt > expected.txt

The number is how many vertices and indices are printed per buffer; the test has the same number in
`SAMPLES`. The values in the repository come from Luanti 5.17 on arm64. The tests look for
Mineclonia in `~/dev/mineclonia` or in the folder named by `MINECLONIA`.

## Comparing more

With `RUANTI_MODEL_REFERENCE` the test reads another file, which has to be made with the number
100000 or with more than any buffer has. This way all vertices can be compared. Lines in the list
that start with `extra/` are looked up in the folder `EXTRA_MODELS`, so any files can be compared,
broken ones as well. Expect differences where Luanti computes with NaN or reads memory it never
wrote.
