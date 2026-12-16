# `wasmer-extension`

Instance extensions: host bindings that extend whatever instantiates a
WebAssembly module.

An extension gives a module the imports it asks for and gets each instance, with its
memory, once it exists:

- `InstanceExtension::provides_import` declares what the extension provides.
- `InstanceExtension::prepare_imports` adds those imports for one instance and
  returns its `InstanceAttachment`.
- `InstanceAttachment::configure` gets the instance and its memory before any
  of its code runs, and `InstanceAttachment::deactivate` lets go of them.

An extension names no runtime. What instantiates the module passes it an
`InstanceContext`, which answers the two things a host binding needs of its
runtime: whether the instance has work pending that a blocking call has to
return for, and how far its memory may grow.

The WASIX v2 machine runs these extensions on every instance it creates: a
process's main module, its threads, the images it `execve`s and the side
modules it loads (`MachineBuilder::instantiation_hook`).

## Extensions made for one command

An instance extension sees one instance at a time. A binding that needs something
before the first instance exists, or for all of a command's instances at once, is
made for each command from a `CommandScope`, and asks its runtime there:

- `CommandScope::configure_engines` gives the command engines of its own, each
  changed by the extension before it compiles anything.
- `CommandScope::on_kill` is called when the command is ended by force.
- `CommandScope::guest_stack_size` sets the least stack of its guest threads.
- `CommandScope::compiler` compiles modules as the command's own are compiled.

The runtime reads what was asked for with `CommandScope::into_requests`.
