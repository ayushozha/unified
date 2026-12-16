// What the child of exec-busy-kill-dylink spins in.
void *side_spin(void *arg)
{
	for (volatile unsigned long i = 0;; i++) {
	}
	return arg;
}
