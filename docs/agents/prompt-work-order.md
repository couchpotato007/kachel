# The work order for a part of `prompt`

The template for an instance that builds a part of the shell from the outside (ADR 0123). The main session copies it, fills in the
part in capitals, and adds no hint that comes from the sources of Kachel.

    # TITLE OF THE TICKET (#N)

    ## What to build
    THE TICKET'S TEXT, THE LOOK AND THE STRUCTURE THAT THE MAIN SESSION DECIDED

    ## Done when
    THE ACCEPTANCE CRITERIA

    ## Rules
    - The shell is in `/work/prompt`, and your commands run there. Kachel is the binary `kachel`. What you know about it comes from `kachel doc`,
      `kachel doc guides`, `kachel doc guide NAME`, `kachel explain CODE`, and from trying. Do not guess from other languages: look it up.
    - There are no sources, no examples and no web. When a guide sends you to `examples/bar` or to an ADR, that is a finding.
    - Test first: write the headless test or the package `test`, see it fail, then write the code. A part is driven as a user does (open, press,
      type, by mouse and by keyboard alone), with the fake of its service and without it.
    - `kachel check` is clean and the files are formatted with `kachel fmt` before you report.
    - Never work around something silently. Whatever was missing, awkward, misleading or broken goes into `FINDINGS.md`, in its form, when it
      happens: the code as it is and as it should be. A text that you misunderstood is a finding too.
    - If you cannot go on without an answer that the documentation does not give, write the finding, leave that piece out, and go on with the
      rest. The question itself belongs in the report.
    - A blocker is a user story that cannot be met even with a detour, or a budget that Kachel itself breaks. Nothing else is one.

    ## Report
    Each criterion with the test that shows it; what you decided yourself; what is not done or not sure; the numbers of the new findings. Say
    only what you ran.
