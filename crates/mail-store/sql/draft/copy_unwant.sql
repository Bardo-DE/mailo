UPDATE draft_copy SET wanted = 'removed' WHERE draft = ? AND id IS NOT ? AND wanted = 'kept'
