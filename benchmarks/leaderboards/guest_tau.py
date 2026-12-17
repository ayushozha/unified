"""Fresh Sierra test environment for each replay. No task or reward details in observations."""

import json
import sys


def evaluate(request):
    from tau_bench.envs import get_env
    from tau_bench.types import Action

    domain, index = request["domain"], request["index"]
    env = get_env(domain, "llm", "offline", "test", task_index=index)
    if request["operation"] == "setup":
        return {
            "agent": {"policy": env.wiki, "rules": env.rules, "tools": env.tools_info},
            "simulator": {"instruction": env.task.instruction},
            "count": len(env.tasks),
        }
    done = False
    observations = []
    reward = None
    for item in request["steps"]:
        if done:
            raise ValueError("action after termination")
        action = Action(name=item["name"], kwargs=item["kwargs"])
        if action.name == "respond":
            env.user.reply = item["reply"]
        step = env.step(action)
        observations.append(step.observation)
        done = step.done
        if done:
            reward = step.reward
    return {"observations": observations, "done": done, "reward": reward}


if __name__ == "__main__":
    sys.path.insert(0, "/workspace")
    print(json.dumps([evaluate(r) for r in json.load(sys.stdin)], allow_nan=False))
