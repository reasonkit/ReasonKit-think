# Prompt: feature-triage-workflow

Use this prompt when ranking TODO features by feasibility and impact.

It tells the calling agent to read the files first, extract a grounded feature
packet, then call ReasonKit Auto and Map mode. It explicitly blocks fabrication:
no feature names, dependencies, effort estimates, or implementation claims should
be stated unless they came from the supplied file excerpts.
