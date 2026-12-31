program Ft8Demo;
{$mode objfpc}{$H+}
uses Interfaces, Forms, ConsoleWindow;
begin
  DemoMode := True;
  Application.Initialize;
  Application.CreateForm(TFt8Console, Console);
  Console.StartDemo;
  Application.Run;
end.
