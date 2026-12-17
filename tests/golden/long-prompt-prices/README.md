# Long prompts are priced at their own rows

Anthropic prices a Claude Haiku 5.5 call whose prompt is over 100,000 tokens higher: 0.50 and 2.50 per million for input and output instead of 0.10 and 0.50, cache reads 0.05 instead of 0.01 (ADR 0037). The prompt is input, cache reads and cache writes of the one call; output does not count. The managed table holds those prices under `above_100k/claude-haiku-5-5`.

- S1/1: 200,000 input and 20,000 output, over the threshold: 0.10 + 0.05 = 0.15 (not 0.03).
- S1/2: 20,000 input, 100,000 cache reads and 10,000 output, a prompt of 120,000: 0.01 + 0.005 + 0.025 = 0.04.
- S1/3: 100,000 input and 20,000 output, exactly at the threshold and not over it: 0.01 + 0.01 = 0.02.
- S2/1: 1,000 input and 200,000 output, a short prompt: 0.0001 + 0.10 = 0.1001.

Each call is priced on its own, so S1 is 0.21 although its three calls add up to 320,000 input tokens. Total 0.3101.
