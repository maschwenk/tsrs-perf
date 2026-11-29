# When a circular type is first read by another file

On the integration tip, an inferred field in Sequelize could acquire the type `any` if another
file compared two instantiations of its class first. Fast mode now obtains the field's class type
from its explicit constructor and type arguments. The same fixes also stabilized five of
ten small projects involving circular types. None of the four changes below alters a conformance
expectation.

## Sequelize

The field's initializer constructs a registry with an explicit type parameter and passes
`this` to its constructor. To compare two instantiations of the enclosing class, the checker
measures how substituting different type arguments affects assignability. This measurement
reads the field. Checking the initializer's arguments while determining the field's type asks
whether `this` is assignable to the constructor parameter. That comparison can return to the
same field. The checker then saves `any` as the field's inferred type. Later calls on the registry
can report that an untyped method cannot take type arguments.

During variance measurement, fast mode can read the result of `new C<T>(...)` directly when
`C` is a concrete class with a public constructor and the arguments name the class's full set
of type parameters. It checks the arguments and constraints when checking the field declaration.
The regression fixture uses three small files and includes an invalid numeric constructor
argument. The old build reported the field as circular, and a generic method call either passed
or failed depending on file order. The changed build preserves both the bad-argument error and
an independent assignment error in all twelve combinations of root order and checker assignment.

## The small circular-type projects

Each setting ran forty times with work stealing enabled, using one, four and sixteen checkers on
the full machine and with two-core affinity. Each project had four multithreaded settings that
differed on the integration tip. We compared raw stdout, stderr and exit status with the same
binary's uncapped, single-checker output. Together these are 2,400 runs per build. Separate
experiments reversed root files and used fixed random assignments.

| Project | Stable settings gained | What changed |
| --- | ---: | --- |
| 02, circular type parameter defaults | 4 of 4 | Mark every parameter whose default depends on itself. Previously the first repeated parameter received the error, and two checkers could also report neither. |
| 11, recursive comparison and overloads | 4 of 4 | A comparison that succeeds by assuming its active outer pair relates keeps that assumption when read from the relation cache. Turning it into an unconditional success changed overload selection. |
| 13, a callback accepting a recursive generic | 4 of 4 | While measuring the variance of `Store<T>`, comparing its listeners by their variance asks for the unfinished variance of `Store<T[]>`. Comparing the actual callback signatures at that edge preserves the invalid listener assignment. |
| 23, 26, 28, mutually importing callback initializers | 12 of 12 | An unfinished module constant can temporarily have type `any`. The checker only saves its completed type. A consumer now sees a function or an object, so the invalid number argument consistently produces TS2345 or TS2322. |
| 27, tuples returned by callbacks | 0 of 4 | Callback inference can still choose `unknown` or `number` within nested tuples. The original one-checker program reports no circular constant. |
| 10, a class with an inferred field | 0 of 4 | Recomputing variance to a fixed point stabilized this project in experiments. It changed five existing diagnostic baselines, including an override error becoming an implementation error. |
| 30, a circular mapped property | 0 of 4 | Reporting the error at the original property's declaration stabilized the sample, but moved an expected error location in the conformance suite. |
| 60, a missing import and a spelling suggestion | 0 of 4 | Checking spelling before resolving an irrelevant alias stabilized this sample. The two corresponding conformance tests are discussed below. |

An earlier variant forced all four callback cycles to remain visible across local inference
restarts. It made their bytes repeat, but it lost real assignment errors in three projects.
For example, a conditional expression whose two branches are functions still returns a
function regardless of a cycle in the return value. A changed fixture requires the checker
to reject this function where a number is needed. The five-line historical cache change also
recovered these three errors, but changed 39 conformance entries. The narrower rule only
withholds the result of the variable's own unfinished inference. Measurements of the broader
rule appear in [the Dify investigation](determinism-dify-optional-member.md).

### Which conformance changes have direct order evidence?

The spelling-suggestion experiment removes two spurious TS2303 errors from each of
`declarationEmitUnknownImport` and `declarationEmitUnknownImport2`. Each declares an alias
for a missing name. We retained the complete original declaration and added a second file that
imports it. The compiler test runner checked the two file orders with one and four checkers and
four fixed assignments. Before the change, the same original file produced either two or four
diagnostics in the first case and either four or six in the second. The change always gave
two and four respectively. The second case retained its syntax errors. The additional errors
in both cases were duplicate circular-alias diagnoses, triggered by resolving aliases whose
names could never be suggested. These two changes have evidence for a separate fast-history
expectation decision.

The mapped-property experiment changes the location of one TS2615 in `recursiveMappedTypes`.
It moves the diagnosis from the use at line 79 to the type annotation at line 73. The declaration
annotation itself is circular. The experiment leaves the other eight diagnostics alone.
The integration test runner reported line 73 when collecting only diagnostics and line 79
when also collecting type and symbol information, with both one and four checkers. The
experimental change reported line 73 in every case.

For the two variance samples, giving the entire cycle an unmeasurable variance forced structural
comparisons and consumed over 9 GiB on Sequelize before termination. A simultaneous fixed-point
calculation was cheaper on Sequelize, but it changes existing type checking. Isolating the
ordinary relation caches at variance entry or at a canonical restart alone did not stabilize
either sample.

The public test projects came from the [determinism samples at the tested revision](https://github.com/RyanCavanaugh/determinism-samples/tree/9fa4d7a07f3b2ddc3f12a1d3acd70bffcfdf3d76).
