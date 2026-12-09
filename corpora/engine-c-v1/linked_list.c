#include <stdlib.h>
typedef struct Node { int value; struct Node *next; } Node;
Node *push(Node *head, int value) {
    Node *node = malloc(sizeof *node);
    if (!node) return head;
    *node = (Node){ .value = value, .next = head };
    return node;
}
