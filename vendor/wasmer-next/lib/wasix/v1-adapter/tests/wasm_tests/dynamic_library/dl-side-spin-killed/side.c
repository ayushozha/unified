// What the child of dl-side-spin-killed spins in.
void *side_spin(void *arg)
{
	for (volatile unsigned long i = 0;; i++) {
	}
	return arg;
}
