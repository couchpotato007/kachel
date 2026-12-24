-- The command `:Kachel` (#211). Its subcommands are in `lua/kachel/command.lua`, which is read at the first use.
vim.api.nvim_create_user_command('Kachel', function(args)
  require('kachel.command').run(args.fargs)
end, {
  nargs = '*',
  desc = 'Kachel: explain, annotate or run',
  complete = function(lead, line)
    return require('kachel.command').complete(lead, line)
  end,
})
