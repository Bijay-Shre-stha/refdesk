# Struct Vec

```
pub struct Vec<T> { /* private fields */ }
```

A contiguous growable array type, written as `Vec<T>`, short for ‘vector’.

## Examples

```
let mut vec = Vec::new();
vec.push(1);
vec.push(2);

assert_eq!(vec.len(), 2);
```

See [`Vec::with_capacity`](struct.Vec.html#method.with_capacity) to preallocate. Capacity grows by:

- doubling when full, and
- never shrinking implicitly.

## Implementations

### impl<T> [Vec](struct.Vec.html)<T>

#### pub fn push(&mut self, value: T)

Appends an element to the back of a collection.

##### Panics

Panics if the new capacity exceeds `isize::MAX` bytes.
