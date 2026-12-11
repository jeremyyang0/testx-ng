package command

// NewRegistry 注册平台全部受控业务命令并返回统一的 CommandBus 实例。
// 系统管理、鉴权、凭据与通知配置等高危管理接口受 ForbiddenPermissionPrefixes 强制隔离，不会暴露给 AI/MCP。
func NewRegistry(deps Deps) (*Bus, error) {
	var cmds []Command
	if deps.Bridge != nil {
		cmds = append(cmds, executionCommands(deps)...)
		cmds = append(cmds, projectCommands(deps)...)
		cmds = append(cmds, machineCommands(deps)...)
	}
	if deps.Templates != nil {
		cmds = append(cmds, templateCommands(deps)...)
	}
	if deps.Frameworks != nil {
		cmds = append(cmds, frameworkCommands(deps)...)
	}
	cmds = append(cmds, readCommands(deps)...)
	return NewBus(deps.RBAC, cmds...)
}
